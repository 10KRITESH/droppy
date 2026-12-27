// Single-instance IPC over a private Unix domain socket ($XDG_RUNTIME_DIR/handy.sock),
// guarded by handy.lock so stale sockets from crashed owners self-heal cleanly.
use anyhow::{Context, Result, bail};
use rustix::{
    fs::{Mode, OFlags, fchmod},
    process::getuid,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_MSG_BYTES: u64 = 4096;
const CLIENT_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Toggle,
    ToggleWithScreen,
    ToggleRegion,
    Quit,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Running {
        visible: bool,
        waiting: bool,
        model: String,
        auto_approve: bool,
    },
}

pub enum OpenOutcome {
    Owner(Server),
    Forwarded(Reply),
    NotRunning,
}

pub struct Server {
    _lock: File,
    sock_path: PathBuf,
    pub listener: UnixListener,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.sock_path);
    }
}

pub fn open(dir: &Path, cmd: Command) -> Result<OpenOutcome> {
    let lock_path = dir.join("handy.lock");
    let sock_path = dir.join("handy.sock");
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(&lock_path)
        .context("Open instance lockfile")?;
    let meta = lock.metadata()?;
    if !meta.is_file() || meta.uid() != getuid().as_raw() {
        bail!("Unsafe lockfile ownership or type");
    }
    match lock.try_lock() {
        Ok(()) => {
            if matches!(cmd, Command::Quit | Command::Status) {
                return Ok(OpenOutcome::NotRunning);
            }
            // Clear any stale socket left behind by an earlier crash.
            let _ = fs::remove_file(&sock_path);
            let listener = UnixListener::bind(&sock_path).context("Bind handy.sock")?;
            let _ = fchmod(&listener, Mode::RUSR | Mode::WUSR);
            listener.set_nonblocking(true)?;
            Ok(OpenOutcome::Owner(Server {
                _lock: lock,
                sock_path,
                listener,
            }))
        }
        Err(TryLockError::WouldBlock) => {
            let reply = send_client(&sock_path, cmd)?;
            Ok(OpenOutcome::Forwarded(reply))
        }
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn send_client(sock_path: &Path, cmd: Command) -> Result<Reply> {
    let mut stream = UnixStream::connect(sock_path).context("Connect to running Handy")?;
    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    let mut buf = serde_json::to_vec(&cmd)?;
    buf.push(b'\n');
    stream.write_all(&buf)?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_MSG_BYTES)).read_line(&mut line)?;
    if line.is_empty() {
        return Ok(Reply::Ok);
    }
    serde_json::from_str::<Reply>(&line).context("Decode Handy IPC reply")
}

impl Server {
    /// Drain up to 8 pending IPC commands without blocking the event loop.
    pub fn poll_commands(&self, mut respond: impl FnMut(Command) -> Reply) {
        for _ in 0..8 {
            let (stream, _) = match self.listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            let _ = stream.set_read_timeout(Some(CLIENT_TIMEOUT));
            let _ = stream.set_write_timeout(Some(CLIENT_TIMEOUT));
            let Ok(mut read_half) = stream.try_clone() else {
                continue;
            };
            let mut line = String::new();
            let read_ok = BufReader::new((&mut read_half).take(MAX_MSG_BYTES))
                .read_line(&mut line)
                .is_ok();
            if !read_ok || line.trim().is_empty() {
                continue;
            }
            let Ok(cmd) = serde_json::from_str::<Command>(&line) else {
                continue;
            };
            let reply = respond(cmd);
            if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                bytes.push(b'\n');
                let mut writer = stream;
                let _ = writer.write_all(&bytes);
                let _ = writer.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_round_trip_status_and_quit() {
        let dir = std::env::temp_dir().join(format!("handy-ipc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Stale socket should self-heal when lock is free.
        fs::write(dir.join("handy.sock"), b"stale").unwrap();
        let OpenOutcome::Owner(server) = open(&dir, Command::Toggle).unwrap() else {
            panic!("expected owner");
        };
        let dir_client = dir.clone();
        let handle = std::thread::spawn(move || {
            let OpenOutcome::Forwarded(reply) = open(&dir_client, Command::Status).unwrap() else {
                panic!("expected forwarded");
            };
            reply
        });
        let mut received = Vec::new();
        for _ in 0..100 {
            server.poll_commands(|cmd| {
                received.push(cmd);
                Reply::Running {
                    visible: true,
                    waiting: false,
                    model: "gemini-helium-low".into(),
                    auto_approve: false,
                }
            });
            if !received.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let reply = handle.join().unwrap();
        assert_eq!(received, vec![Command::Status]);
        assert!(matches!(
            reply,
            Reply::Running {
                visible: true,
                waiting: false,
                ..
            }
        ));
        let sock = dir.join("handy.sock");
        drop(server);
        assert!(!sock.exists());
        assert!(matches!(
            open(&dir, Command::Quit).unwrap(),
            OpenOutcome::NotRunning
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
