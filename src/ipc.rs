// Single-instance IPC over a private Unix domain socket ($XDG_RUNTIME_DIR/droppy.sock),
// guarded by droppy.lock so stale sockets from crashed owners self-heal cleanly.
use anyhow::{Context, Result, bail};
use rustix::{fs::OFlags, process::getuid};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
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
    RevokeGrants,
    CancelTask,
    Quit,
    Reload,
    Status,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Busy,
    Error {
        reason: String,
    },
    Running {
        visible: bool,
        waiting: bool,
        #[serde(default)]
        provider: crate::config::ProviderKind,
        model: String,
        auto_approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sandbox: Option<bool>,
        #[serde(default)]
        active_grants: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pi_tools: Option<Vec<String>>,
    },
}

pub enum OpenOutcome {
    Owner(Server),
    Forwarded(Reply),
    NotRunning,
}

pub struct Server {
    lock: File,
    socket_id: (u64, u64),
    sock_path: PathBuf,
    pub listener: UnixListener,
    pending: Vec<Client>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(meta) = fs::symlink_metadata(&self.sock_path)
            && meta.file_type().is_socket()
            && (meta.dev(), meta.ino()) == self.socket_id
        {
            let _ = fs::remove_file(&self.sock_path);
        }
        // A concurrently forked helper may briefly share the open file description.
        let _ = self.lock.unlock();
    }
}

pub fn open(dir: &Path, cmd: Command) -> Result<OpenOutcome> {
    let runtime = fs::symlink_metadata(dir)?;
    if !dir.is_absolute()
        || !runtime.is_dir()
        || runtime.uid() != getuid().as_raw()
        || runtime.mode() & 0o077 != 0
    {
        bail!("droppy requires a private XDG_RUNTIME_DIR");
    }
    let lock_path = dir.join("droppy.lock");
    let sock_path = dir.join("droppy.sock");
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
    rustix::fs::fchmod(&lock, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR)
        .context("Set instance lockfile permissions")?;
    match lock.try_lock() {
        Ok(()) => {
            if matches!(
                cmd,
                Command::Quit
                    | Command::Status
                    | Command::Reload
                    | Command::RevokeGrants
                    | Command::CancelTask
            ) {
                return Ok(OpenOutcome::NotRunning);
            }
            // Clear any stale socket left behind by an earlier crash.
            match fs::symlink_metadata(&sock_path) {
                Ok(meta) if meta.file_type().is_socket() && meta.uid() == getuid().as_raw() => {
                    fs::remove_file(&sock_path)?
                }
                Ok(_) => bail!("Refusing to replace unrelated droppy.sock"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let tmp_path = dir.join(format!(
                ".droppy-{}-{:x}.sock",
                std::process::id(),
                stamp & 0xffff_ffff
            ));
            let listener = UnixListener::bind(&tmp_path).context("Bind droppy.sock")?;
            let prepared = (|| -> Result<(u64, u64)> {
                // Restrict permissions on the private temp name before exposing droppy.sock.
                fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
                listener.set_nonblocking(true)?;
                let meta = fs::symlink_metadata(&tmp_path)?;
                let id = (meta.dev(), meta.ino());
                fs::rename(&tmp_path, &sock_path)?;
                Ok(id)
            })();
            let socket_id = match prepared {
                Ok(id) => id,
                Err(err) => {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(err);
                }
            };
            Ok(OpenOutcome::Owner(Server {
                lock,
                socket_id,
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
    use rustix::io::Errno;
    use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
    let deadline = Instant::now() + CLIENT_TIMEOUT;
    let address = SocketAddrUnix::new(sock_path)?;
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .context("droppy IPC deadline exceeded")
    };
    let mut stream = loop {
        remaining()?;
        let fd = net::socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
            None,
        )?;
        match net::connect(&fd, &address) {
            Ok(()) => break UnixStream::from(fd),
            Err(Errno::NOENT | Errno::CONNREFUSED | Errno::AGAIN | Errno::INTR) => {
                std::thread::sleep(Duration::from_millis(4).min(remaining()?))
            }
            Err(e) => return Err(e).context("Connect to running droppy"),
        }
    };
    stream.set_nonblocking(false)?;
    let mut buf = serde_json::to_vec(&cmd)?;
    buf.push(b'\n');
    let mut written = 0;
    while written < buf.len() {
        stream.set_write_timeout(Some(remaining()?))?;
        match stream.write(&buf[written..]) {
            Ok(0) => bail!("Peer closed IPC socket before reading request"),
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    let mut line = Vec::new();
    let mut chunk = [0; MAX_MSG_BYTES as usize];
    loop {
        stream.set_read_timeout(Some(remaining()?))?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if n == 0 || line.len() + n > chunk.len() {
            bail!("Incomplete or oversized IPC reply");
        }
        line.extend_from_slice(&chunk[..n]);
        if line.contains(&b'\n') {
            break;
        }
    }
    serde_json::from_slice::<Reply>(&line).context("Decode droppy IPC reply")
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
        let Some(bytes) = self.reply.as_mut() else {
            return Ok(false);
        };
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
    fn unrelated_socket_paths_survive_startup_and_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("droppy.sock");
        fs::write(&path, b"keep").unwrap();
        assert!(open(dir.path(), Command::Toggle).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        fs::remove_file(&path).unwrap();
        let owner = open(dir.path(), Command::Toggle).unwrap();
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"replacement").unwrap();
        drop(owner);
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
    }
    #[test]
    fn socket_round_trip_status_and_quit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        // Stale socket should self-heal when lock is free.
        drop(UnixListener::bind(dir.join("droppy.sock")).unwrap());
        let OpenOutcome::Owner(mut server) = open(&dir, Command::Toggle).unwrap() else {
            panic!("expected owner");
        };
        assert_eq!(
            fs::metadata(&server.sock_path).unwrap().mode() & 0o777,
            0o600
        );
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                std::ffi::OsString::from("droppy.lock"),
                std::ffi::OsString::from("droppy.sock")
            ]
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
                    provider: crate::config::ProviderKind::Agy,
                    model: "gemini-helium-low".into(),
                    auto_approve: false,
                    sandbox: Some(false),
                    active_grants: 0,
                    pi_tools: None,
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
        assert_eq!(
            serde_json::to_string(&Reply::Busy).unwrap(),
            r#"{"status":"busy"}"#
        );
        let sock = dir.join("droppy.sock");
        drop(server);
        assert!(!sock.exists());
        assert!(matches!(
            open(&dir, Command::Quit).unwrap(),
            OpenOutcome::NotRunning
        ));
    }

    proptest::proptest! {
        #[test]
        fn invalid_or_oversize_ipc_frames_never_invoke_respond(
            payload in proptest::collection::vec(proptest::num::u8::ANY, 0..4300),
            missing_newline in proptest::bool::ANY,
        ) {
            let mut data = payload;
            if missing_newline {
                data.retain(|&b| b != b'\n');
            }
            let (server_end, mut client_end) = std::os::unix::net::UnixStream::pair().unwrap();
            server_end.set_nonblocking(true).unwrap();
            client_end.set_nonblocking(true).unwrap();
            let _ = client_end.write_all(&data);
            let mut client = Client {
                stream: server_end,
                deadline: Instant::now() + CLIENT_TIMEOUT,
                request: Vec::new(),
                reply: None,
            };
            let mut called = false;
            let _ = client.advance(&mut |_| {
                called = true;
                Reply::Ok
            });
            if missing_newline || data.len() > 4096 {
                proptest::prop_assert!(!called);
            }
        }
    }
}
