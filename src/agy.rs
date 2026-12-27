// A single AGY stream carries every turn until Dropy closes, the user
// changes model/approval mode, or the process stops. Never resume an unrelated global chat.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    time::Duration,
};

const MAX_STDERR_BYTES: usize = 4096;
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;
const ALLOWED_ENV_EXACT: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "LANG",
    "TERM",
    "COLORTERM",
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "DBUS_SESSION_BUS_ADDRESS",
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
    let default = home.join("personal_apps/dropy");
    if default.is_dir() {
        return default;
    }
    home.to_path_buf()
}

pub fn command() -> Result<Command> {
    let home = std::env::var_os("HOME").context("Missing HOME")?;
    let home_path = Path::new(&home);
    let mut cmd = Command::new(home_path.join(".local/bin/agy"));
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if let Some(name) = k.to_str()
            && (ALLOWED_ENV_EXACT.contains(&name)
                || name.starts_with("XDG_")
                || name.starts_with("LC_"))
        {
            cmd.env(k, v);
        }
    }
    cmd.current_dir(app_dir(home_path)).env("NO_COLOR", "1");
    Ok(cmd)
}
fn configure(cmd: &mut Command, model: &str, conversation: Option<&str>, auto_approve: bool) {
    // The variant already includes its effort. AGY rejects an extra --effort.
    cmd.args(["--agent", "dropy-chat", "--model", model]);
    if auto_approve {
        cmd.arg("--dangerously-skip-permissions");
    }
    cmd.args([
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--print-timeout",
        "180s",
    ]);
    if let Some(id) = conversation {
        cmd.args(["--conversation", id]);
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
pub fn run_stdout_bounded(mut cmd: Command, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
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
        if now >= deadline {
            terminate_group(child, false);
            bail!("Command timed out");
        }
        let rem = deadline.saturating_duration_since(now);
        let ts = Timespec::try_from(rem).ok();
        let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => {
                terminate_group(child, false);
                return Err(e.into());
            }
            Ok(0) => {
                terminate_group(child, false);
                bail!("Command timed out");
            }
            Ok(_) => {}
        }
        loop {
            match stdout.read(&mut buf) {
                Ok(0) => {
                    let status = child.wait()?;
                    if !status.success() {
                        bail!("Command exited with {status}");
                    }
                    return Ok(data);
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

#[derive(Deserialize)]
struct RawEvent<'a> {
    #[serde(default)]
    event: &'a str,
    #[serde(default)]
    conversation_id: Option<&'a str>,
    #[serde(default)]
    error: Option<&'a str>,
    #[serde(default)]
    message: Option<&'a str>,
    #[serde(default)]
    step_type: Option<&'a str>,
    #[serde(default)]
    text_delta: Option<&'a str>,
    #[serde(default)]
    status: Option<&'a str>,
    #[serde(default)]
    response: Option<&'a str>,
    #[serde(default)]
    init: Option<RawPayload<'a>>,
    #[serde(default)]
    step_update: Option<RawPayload<'a>>,
    #[serde(default)]
    result: Option<RawPayload<'a>>,
}

#[derive(Deserialize, Default)]
struct RawPayload<'a> {
    #[serde(default)]
    conversation_id: Option<&'a str>,
    #[serde(default)]
    step_type: Option<&'a str>,
    #[serde(default)]
    text_delta: Option<&'a str>,
    #[serde(default)]
    status: Option<&'a str>,
    #[serde(default)]
    response: Option<&'a str>,
    #[serde(default)]
    error: Option<&'a str>,
    #[serde(default)]
    message: Option<&'a str>,
}

#[derive(Serialize)]
struct OutgoingEvent<'a> {
    event: &'static str,
    message: OutgoingMessage<'a>,
}

#[derive(Serialize)]
struct OutgoingMessage<'a> {
    role: &'static str,
    content: OutgoingContent<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum OutgoingContent<'a> {
    Text(&'a str),
    Blocks(Vec<ContentBlock<'a>>),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentBlock<'a> {
    Text { text: &'a str },
    Image { source: ImageSource<'a> },
}

#[derive(Serialize)]
struct ImageSource<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    media_type: &'a str,
    data: &'a str,
}

fn valid_conv_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() < 256
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn parse(line: &[u8], events: &mut Vec<Event>) {
    let Ok(v) = serde_json::from_slice::<RawEvent<'_>>(line) else {
        return;
    };
    let nested = match v.event {
        "init" => v.init.as_ref(),
        "step_update" => v.step_update.as_ref(),
        "result" => v.result.as_ref(),
        _ => None,
    };
    if matches!(v.event, "init" | "result")
        && let Some(id) = v
            .conversation_id
            .or_else(|| nested.and_then(|d| d.conversation_id))
        && valid_conv_id(id)
    {
        events.push(Event::Conversation(id.to_owned()));
    }
    let step_type = nested.and_then(|d| d.step_type).or(v.step_type);
    let text_delta = nested.and_then(|d| d.text_delta).or(v.text_delta);
    let status = nested.and_then(|d| d.status).or(v.status);
    let response = nested.and_then(|d| d.response).or(v.response);
    match v.event {
        "step_update" if step_type == Some("agent_response") => {
            if let Some(delta) = text_delta.filter(|s| !s.is_empty()) {
                events.push(Event::Delta(delta.to_owned()));
            }
        }
        "step_update" if step_type == Some("tool") => events.push(Event::Tool),
        "result" if status == Some("SUCCESS") => {
            events.push(Event::Done(response.unwrap_or("").to_owned()));
        }
        "result" | "error" => {
            let reason = nested
                .and_then(|d| d.error.or(d.message))
                .or(v.error)
                .or(v.message)
                .unwrap_or("AGY could not complete this turn.");
            events.push(Event::Failed(reason.to_owned()));
        }
        _ => {}
    }
}
impl Job {
    pub fn start(model: &str, conversation: Option<&str>, auto_approve: bool) -> Result<Self> {
        if !crate::models::validate_id(model) {
            bail!("Invalid model identifier");
        }
        let mut cmd = command()?;
        configure(&mut cmd, model, conversation, auto_approve);
        Self::launch(cmd)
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
    pub fn send(&mut self, prompt: &str) -> Result<()> {
        self.send_content(OutgoingContent::Text(prompt))
    }
    pub fn send_with_image(&mut self, prompt: &str, jpeg_b64: &str) -> Result<()> {
        self.send_content(OutgoingContent::Blocks(vec![
            ContentBlock::Text { text: prompt },
            ContentBlock::Image {
                source: ImageSource {
                    kind: "base64",
                    media_type: "image/jpeg",
                    data: jpeg_b64,
                },
            },
        ]))
    }
    fn send_content(&mut self, content: OutgoingContent<'_>) -> Result<()> {
        if self.pending() {
            bail!("Still sending the previous request")
        }
        let payload = OutgoingEvent {
            event: "user",
            message: OutgoingMessage {
                role: "user",
                content,
            },
        };
        self.unsent = serde_json::to_vec(&payload)?;
        self.unsent.push(b'\n');
        self.flush()
    }
    fn flush(&mut self) -> Result<()> {
        while self.pending() {
            match self.input.write(&self.unsent) {
                Ok(0) => bail!("AGY input closed"),
                Ok(n) => {
                    self.unsent.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    pub fn read(&mut self) -> Result<Vec<Event>> {
        self.drain_stderr();
        let mut events = Vec::new();
        let mut buf = [0; 16384];
        // Bound work per dispatch so a burst of tool output cannot starve Wayland.
        for _ in 0..16 {
            match self.output.read(&mut buf) {
                Ok(0) => {
                    if !self.partial.is_empty() {
                        parse(&self.partial, &mut events);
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
                            parse(&self.partial, &mut events);
                            self.partial.clear();
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        self.flush()?;
        Ok(events)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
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
        configure(&mut cmd, "gemini-helium-low", Some("dropy-session"), false);
        let args: Vec<_> = cmd.get_args().map(|v| v.to_str().unwrap()).collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--conversation", "dropy-session"])
        );
        assert!(args.windows(2).any(|w| w == ["--agent", "dropy-chat"]));
        assert!(!args.contains(&"--dangerously-skip-permissions"));
        assert!(!args.contains(&"--effort") && !args.contains(&"-p"));

        let mut auto = Command::new("agy");
        configure(&mut auto, "gemini-helium-low", None, true);
        let auto_args: Vec<_> = auto.get_args().map(|v| v.to_str().unwrap()).collect();
        assert!(auto_args.contains(&"--dangerously-skip-permissions"));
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
    fn events() {
        let mut events = vec![];
        for line in [
            r#"{"event":"init","conversation_id":"abc"}"#,
            r#"{"event":"step_update","step_update":{"step_type":"thinking","text_delta":"private"}}"#,
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"Hi"}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Hi!"}}"#,
        ] {
            parse(line.as_bytes(), &mut events);
        }
        assert_eq!(
            events,
            vec![
                Event::Conversation("abc".into()),
                Event::Delta("Hi".into()),
                Event::Done("Hi!".into())
            ]
        );
    }
    #[test]
    fn two_turns_one_process() {
        let mut mock = Command::new("/usr/bin/awk");
        mock.args(["-W","interactive",r#"{ print "{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"" NR "\"}}"; fflush() }"#]);
        let mut job = Job::launch(mock).unwrap();
        let id = job.child.as_ref().unwrap().id();
        for i in 1..=2 {
            job.send("line 1\nline 2").unwrap();
            let mut events = vec![];
            for _ in 0..100 {
                events.extend(job.read().unwrap());
                if !events.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(events, vec![Event::Done(i.to_string())]);
            assert_eq!(job.child.as_ref().unwrap().id(), id);
        }
    }
}
