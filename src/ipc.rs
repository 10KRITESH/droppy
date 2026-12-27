// Single-instance IPC over a private Unix domain socket ($XDG_RUNTIME_DIR/dropy.sock),
// guarded by dropy.lock so stale sockets from crashed owners self-heal cleanly.
use anyhow::{Context, Result, bail};
use rustix::{fs::OFlags, process::getuid};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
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
    pending: Vec<Client>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.sock_path);
    }
}

pub fn open(dir: &Path, cmd: Command) -> Result<OpenOutcome> {
    let runtime = fs::symlink_metadata(dir)?;
    if !dir.is_absolute()
        || !runtime.is_dir()
        || runtime.uid() != getuid().as_raw()
        || runtime.mode() & 0o077 != 0
    {
        bail!("Dropy requires a private XDG_RUNTIME_DIR");
    }
    let lock_path = dir.join("dropy.lock");
    let sock_path = dir.join("dropy.sock");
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
            let listener = UnixListener::bind(&sock_path).context("Bind dropy.sock")?;
            fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            Ok(OpenOutcome::Owner(Server {
                _lock: lock,
                sock_path,
                listener,
                pending: Vec::new(),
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
    let until = Instant::now() + Duration::from_millis(150);
    let mut stream = loop {
        match UnixStream::connect(sock_path) {
            Ok(stream) => break stream,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(4))
            }
            Err(e) => return Err(e).context("Connect to running Dropy"),
        }
    };
    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    let mut buf = serde_json::to_vec(&cmd)?;
    buf.push(b'\n');
    stream.write_all(&buf)?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_MSG_BYTES)).read_line(&mut line)?;
    if line.is_empty() {
        bail!("Empty IPC reply");
    }
    serde_json::from_str::<Reply>(&line).context("Decode Dropy IPC reply")
}

struct Client {
    stream: UnixStream,
    deadline: Instant,
    request: Vec<u8>,
    reply: Option<Vec<u8>>,
}

impl Client {
    fn advance(&mut self, respond: &mut impl FnMut(Command) -> Reply) -> std::io::Result<bool> {
        if Instant::now() >= self.deadline {
            return Ok(false);
        }
        if self.reply.is_none() {
            let mut buf = [0; MAX_MSG_BYTES as usize];
            let n = self.stream.read(&mut buf)?;
            if n == 0 || self.request.len() + n > buf.len() {
                return Ok(false);
            }
            self.request.extend_from_slice(&buf[..n]);
            if !self.request.contains(&b'\n') {
                return Ok(true);
            }
            let Ok(cmd) = serde_json::from_slice(&self.request) else {
                return Ok(false);
            };
            let mut bytes = serde_json::to_vec(&respond(cmd))?;
            bytes.push(b'\n');
            self.reply = Some(bytes);
        }
        let bytes = self.reply.as_mut().unwrap();
        let n = self.stream.write(bytes)?;
        bytes.drain(..n);
        Ok(n != 0 && !bytes.is_empty())
    }
}

impl Server {
    pub fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn poll_commands(&mut self, mut respond: impl FnMut(Command) -> Reply) {
        for _ in 0..8 {
            let Ok((stream, _)) = self.listener.accept() else {
                break;
            };
            if self.pending.len() < 32 && stream.set_nonblocking(true).is_ok() {
                self.pending.push(Client {
                    stream,
                    deadline: Instant::now() + CLIENT_TIMEOUT,
                    request: Vec::new(),
                    reply: None,
                });
            }
        }
        self.pending
            .retain_mut(|client| match client.advance(&mut respond) {
                Ok(keep) => keep,
                Err(e) => matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ),
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_round_trip_status_and_quit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        // Stale socket should self-heal when lock is free.
        fs::write(dir.join("dropy.sock"), b"stale").unwrap();
        let OpenOutcome::Owner(mut server) = open(&dir, Command::Toggle).unwrap() else {
            panic!("expected owner");
        };
        assert_eq!(
            fs::metadata(&server.sock_path).unwrap().mode() & 0o777,
            0o600
        );
        let mut slow = UnixStream::connect(&server.sock_path).unwrap();
        slow.write_all(b"\"sta").unwrap();
        let start = Instant::now();
        server.poll_commands(|_| panic!("partial request"));
        assert!(start.elapsed() < Duration::from_millis(200));
        assert!(server.pending());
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
        let sock = dir.join("dropy.sock");
        drop(server);
        assert!(!sock.exists());
        assert!(matches!(
            open(&dir, Command::Quit).unwrap(),
            OpenOutcome::NotRunning
        ));
    }
}
