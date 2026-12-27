// A single AGY stream carries every turn until Dropy closes, the user
// changes model/approval mode, or the process stops. Never resume an unrelated global chat.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
mod protocol;
use protocol::Protocol;
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};
use zeroize::Zeroize;

const MAX_STDERR_BYTES: usize = 4096;
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;
const ALLOWED_ENV_EXACT: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "TMPDIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

fn app_dir(home: &Path) -> PathBuf {
    if let Some(override_dir) = std::env::var_os("DROPY_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(override_dir);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.join(".agents/agents/dropy-chat.md").is_file()
    {
        return dir.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(2).take(3) {
            if dir.join(".agents/agents/dropy-chat.md").is_file() {
                return dir.into();
            }
        }
    }
    home.to_path_buf()
}

pub fn command() -> Result<Command> {
    let home = std::env::var_os("HOME").context("Missing HOME")?;
    let home_path = Path::new(&home);
    let local = home_path.join(".local/bin/agy");
    let mut cmd = Command::new(if local.is_file() {
        local
    } else {
        PathBuf::from("agy")
    });
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if let Some(name) = k.to_str()
            && (ALLOWED_ENV_EXACT.contains(&name) || name.starts_with("LC_"))
        {
            cmd.env(k, v);
        }
    }
    cmd.current_dir(app_dir(home_path)).env("NO_COLOR", "1");
    Ok(cmd)
}
fn configure(cmd: &mut Command, auto_approve: bool) {
    cmd.args(["acp", "--agent", "dropy-chat", "--sandbox"]);
    if auto_approve {
        cmd.arg("--dangerously-skip-permissions");
    }
}

pub fn drain_pipe(pipe: &mut Option<impl Read>, buf: &mut Vec<u8>, limit: usize, keep_tail: bool) {
    let Some(reader) = pipe.as_mut() else {
        return;
    };
    let mut chunk = [0u8; 4096];
    for _ in 0..8 {
        match reader.read(&mut chunk) {
            Ok(0) => {
                *pipe = None;
                break;
            }
            Ok(n) => {
                if keep_tail {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > limit {
                        buf.drain(..buf.len() - limit);
                    }
                } else if buf.len() < limit {
                    let take = (limit - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => {
                *pipe = None;
                break;
            }
        }
    }
}

pub fn terminate_group(mut child: Child, wait_inline: bool) {
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    let pid = Pid::from_raw(child.id() as i32);
    if let Some(pgid) = pid {
        let _ = kill_process_group(pgid, Signal::TERM);
    }
    let finish = move |mut c: Child| {
        for _ in 0..20 {
            if !matches!(c.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(pgid) = pid {
            let _ = kill_process_group(pgid, Signal::KILL);
        }
        let _ = c.kill();
        let _ = c.wait();
    };
    if wait_inline {
        finish(child);
    } else if std::thread::Builder::new()
        .name("dropy-reap".into())
        .spawn(move || finish(child))
        .is_err()
        && let Some(pgid) = pid
    {
        let _ = kill_process_group(pgid, Signal::KILL);
    }
}

/// Run a subprocess with nonblocking stdout drained via `poll(2)` up to `limit` bytes.
pub fn run_stdout_bounded(cmd: Command, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    let (data, status) = collect_stdout(cmd, limit, timeout, None)?;
    if !status.success() {
        bail!("Command exited with {status}");
    }
    Ok(data)
}

pub fn collect_stdout(
    mut cmd: Command,
    limit: usize,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(Vec<u8>, std::process::ExitStatus)> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            terminate_group(child, false);
            bail!("Missing command stdout");
        }
    };
    if let Err(e) = fcntl_setfl(&stdout, OFlags::NONBLOCK) {
        terminate_group(child, false);
        return Err(e.into());
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let now = std::time::Instant::now();
        if now >= deadline || cancelled() {
            terminate_group(child, false);
            bail!("Command timed out");
        }
        let rem = deadline.saturating_duration_since(now);
        let ts = Timespec::try_from(if cancel.is_some() {
            rem.min(Duration::from_millis(40))
        } else {
            rem
        })
        .ok();
        let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => {
                terminate_group(child, false);
                return Err(e.into());
            }
            Ok(0) => continue,
            Ok(_) => {}
        }
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => {
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(status)) => break status,
                            Ok(None) if !cancelled() && std::time::Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(3))
                            }
                            _ => {
                                terminate_group(child, false);
                                bail!("Command failed to exit before deadline");
                            }
                        }
                    };
                    return Ok((data, status));
                }
                Ok(n) => {
                    if data.len().saturating_add(n) > limit {
                        terminate_group(child, false);
                        bail!("Command output exceeded limit");
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    terminate_group(child, false);
                    return Err(e.into());
                }
            }
        }
    }
}

pub struct Job {
    child: Option<Child>,
    pub output: ChildStdout,
    pub input: ChildStdin,
    pub err: Option<ChildStderr>,
    stderr: Vec<u8>,
    partial: Vec<u8>,
    unsent: Vec<u8>,
    offset: usize,
    protocol: Protocol,
}
#[derive(Debug, PartialEq)]
pub enum Event {
    Conversation(String),
    Delta(String),
    Tool,
    Done(String),
    Failed(String),
    End(String),
}

impl Job {
    pub fn start(model: &str, conversation: Option<&str>, auto_approve: bool) -> Result<Self> {
        if !crate::models::validate_id(model) {
            bail!("Invalid model identifier");
        }
        let mut cmd = command()?;
        configure(&mut cmd, auto_approve);
        let dir = cmd
            .get_current_dir()
            .context("Missing workspace")?
            .to_path_buf();
        let mut job = Self::launch(cmd)?;
        job.protocol = Protocol::start(model, conversation, dir, &mut job.unsent)?;
        job.flush()?;
        Ok(job)
    }
    fn launch(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not launch AGY")?;
        let input = child.stdin.take().context("Missing AGY stdin")?;
        let output = child.stdout.take().context("Missing AGY stdout")?;
        let err = child.stderr.take();
        let session = Self {
            child: Some(child),
            input,
            output,
            err,
            stderr: Vec::new(),
            partial: Vec::new(),
            unsent: Vec::new(),
            offset: 0,
            protocol: Protocol::default(),
        };
        fcntl_setfl(&session.output, OFlags::NONBLOCK)?;
        fcntl_setfl(&session.input, OFlags::NONBLOCK)?;
        if let Some(ref e) = session.err {
            fcntl_setfl(e, OFlags::NONBLOCK)?;
        }
        Ok(session)
    }
    pub fn drain_stderr(&mut self) {
        drain_pipe(&mut self.err, &mut self.stderr, MAX_STDERR_BYTES, true);
    }
    pub fn stop_async(&mut self) {
        if let Some(child) = self.child.take() {
            terminate_group(child, false);
        }
    }
    pub fn pending(&self) -> bool {
        !self.unsent.is_empty()
    }
    pub fn timeout(&self) -> Option<Duration> {
        self.protocol.timeout()
    }
    pub fn send(&mut self, prompt: &str) -> Result<()> {
        self.protocol.submit(prompt, None, &mut self.unsent)?;
        self.flush()
    }
    pub fn send_with_image(&mut self, prompt: &str, image: &str) -> Result<()> {
        self.protocol
            .submit(prompt, Some(image), &mut self.unsent)?;
        self.flush()
    }
    fn flush(&mut self) -> Result<()> {
        while self.pending() {
            match self.input.write(&self.unsent[self.offset..]) {
                Ok(0) => bail!("AGY input closed"),
                Ok(n) => {
                    self.unsent[self.offset..self.offset + n].zeroize();
                    self.offset += n;
                    if self.offset == self.unsent.len() {
                        self.offset = 0;
                        self.unsent.clear();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    pub fn read(&mut self) -> Result<Vec<Event>> {
        if self.timeout() == Some(Duration::ZERO) {
            bail!("AGY timed out");
        }
        self.drain_stderr();
        let mut events = Vec::new();
        let mut buf = [0; 16384];
        // Bound work per dispatch so a burst of tool output cannot starve Wayland.
        for _ in 0..16 {
            match self.output.read(&mut buf) {
                Ok(0) => {
                    if !self.partial.is_empty() {
                        self.protocol
                            .receive(&self.partial, &mut self.unsent, &mut events)?;
                    }
                    self.drain_stderr();
                    let reason = String::from_utf8_lossy(&self.stderr).trim().to_owned();
                    events.push(Event::End(if reason.is_empty() {
                        "AGY closed before replying.".into()
                    } else {
                        reason
                    }));
                    return Ok(events);
                }
                Ok(n) => {
                    for part in buf[..n].split_inclusive(|c| *c == b'\n') {
                        if self.partial.len().saturating_add(part.len()) > MAX_EVENT_BYTES {
                            bail!("Oversized AGY event")
                        }
                        self.partial.extend_from_slice(part);
                        if part.ends_with(b"\n") {
                            self.protocol
                                .receive(&self.partial, &mut self.unsent, &mut events)?;
                            self.partial.clear();
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        if let Err(e) = self.flush() {
            events.push(Event::End(format!("{e:#}")));
        }
        Ok(events)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.unsent.zeroize();
        if let Some(child) = self.child.take() {
            terminate_group(child, true);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments() {
        let mut cmd = Command::new("agy");
        configure(&mut cmd, false);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["acp", "--agent", "dropy-chat", "--sandbox"]);
    }
    #[test]
    fn stdout_eof_does_not_disable_timeout() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec 1>&-; sleep 3"]);
        let start = std::time::Instant::now();
        assert!(run_stdout_bounded(cmd, 100, Duration::from_millis(80)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn rejects_invalid_model_before_spawn() {
        assert!(Job::start("--dangerously-skip-permissions", None, false).is_err());
        assert!(Job::start("", None, false).is_err());
    }
    #[test]
    fn bounds_stderr_tail() {
        let mut mock = Command::new("/usr/bin/sh");
        mock.args(["-c", "printf '%0.sX' $(seq 1 6000) >&2"]);
        let mut job = Job::launch(mock).unwrap();
        let mut events = vec![];
        for _ in 0..100 {
            events.extend(job.read().unwrap());
            if events.iter().any(|e| matches!(e, Event::End(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(job.stderr.len() <= MAX_STDERR_BYTES);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::End(s) if s.len() <= MAX_STDERR_BYTES))
        );
    }

    #[test]
    #[ignore = "uses live AGY and model quota with a synthetic image"]
    fn live_image_and_resume() {
        use base64::Engine;
        let model = "gemini-helium-low";
        let mut job = Job::start(model, None, false).unwrap();
        let mut jpg = Vec::new();
        let row: Vec<u8> = [[0, 0, 255], [255, 255, 0], [255, 0, 255]]
            .into_iter()
            .flat_map(|c| c.repeat(128))
            .collect();
        jpeg_encoder::Encoder::new(&mut jpg, 90)
            .encode(&row.repeat(128), 384, 128, jpeg_encoder::ColorType::Rgb)
            .unwrap();
        job.send_with_image(
            "List the three band colors from left to right. Use no tools.",
            &base64::engine::general_purpose::STANDARD.encode(jpg),
        )
        .unwrap();
        let mut id = None;
        for i in 0..2 {
            let mut answer = String::new();
            'read: loop {
                for event in job.read().unwrap() {
                    match event {
                        Event::Conversation(s) => id = Some(s),
                        Event::Delta(s) => answer.push_str(&s),
                        Event::Done(_) => break 'read,
                        Event::Failed(e) | Event::End(e) => panic!("{e}"),
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let answer = answer.to_lowercase();
            assert!(
                answer.contains("blue")
                    && answer.contains("yellow")
                    && (answer.contains("magenta")
                        || answer.contains("pink")
                        || answer.contains("purple")),
                "{answer}"
            );
            if i == 0 {
                drop(job);
                job = Job::start(model, Some(id.as_deref().unwrap()), false).unwrap();
                job.send("Repeat the three colors from your previous answer in order. No tools.")
                    .unwrap();
            }
        }
    }
}
