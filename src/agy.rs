// A single AGY stream carries every turn until droppy closes, the user
// changes model/approval mode, or the process stops. Never resume an unrelated global chat.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
use std::sync::{
    Mutex, OnceLock,
    mpsc::{self, Sender},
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

fn workspace(dir: &Path) -> Result<PathBuf> {
    if !dir.is_absolute() || !dir.join(".agents/agents/droppy-chat.md").is_file() {
        bail!("Expected an absolute droppy workspace containing .agents/agents/droppy-chat.md");
    }
    Ok(dir.canonicalize()?)
}

pub(crate) fn app_dir() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("DROPPY_DIR").filter(|v| !v.is_empty()) {
        return workspace(Path::new(&dir));
    }
    let exe = std::env::current_exe()?;
    if let Ok(dir) = resolve_app_dir(&exe) {
        return Ok(dir);
    }
    #[cfg(test)]
    if let Ok(dir) = workspace(Path::new(env!("CARGO_MANIFEST_DIR"))) {
        return Ok(dir);
    }
    resolve_app_dir(&exe)
}

fn resolve_app_dir(exe: &Path) -> Result<PathBuf> {
    if let Some(dir) = exe
        .ancestors()
        .skip(1)
        .take(4)
        .find_map(|dir| workspace(dir).ok())
    {
        return Ok(dir);
    }
    // Check <prefix>/share/droppy relative to <prefix>/bin/droppy (covers ~/.local, /usr, custom PREFIX).
    if let Some(share) = exe
        .parent()
        .and_then(Path::parent)
        .map(|prefix| prefix.join("share/droppy"))
        && let Ok(dir) = workspace(&share)
    {
        return Ok(dir);
    }
    for candidate in ["/usr/local/share/droppy", "/usr/share/droppy"] {
        if let Ok(dir) = workspace(Path::new(candidate)) {
            return Ok(dir);
        }
    }
    bail!("Missing droppy agent definition. Set DROPPY_DIR to the installation root.")
}

pub(crate) fn filter_env(cmd: &mut Command) {
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if let Some(name) = k.to_str()
            && (ALLOWED_ENV_EXACT.contains(&name) || name.starts_with("LC_"))
        {
            cmd.env(k, v);
        }
    }
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

fn help_advertises_sandbox(help: &str) -> bool {
    help.split_whitespace().any(|tok| {
        tok == "--sandbox"
            || tok.starts_with("--sandbox=")
            || tok.trim_matches(|c: char| matches!(c, ',' | ':' | '[' | ']' | '(' | ')'))
                == "--sandbox"
    })
}

fn resolve_bin_path(bin_path: &Path) -> PathBuf {
    if bin_path.components().count() == 1
        && let Some(name) = bin_path.to_str()
        && let Some(resolved) = crate::backend::cli::find_binary(name)
    {
        return resolved;
    }
    bin_path.to_path_buf()
}

fn verify_sandbox_capability(bin_path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    type SandboxCache = Option<(PathBuf, u64, i64, bool)>;
    static CACHE: OnceLock<Mutex<SandboxCache>> = OnceLock::new();
    let resolved = resolve_bin_path(bin_path);
    let meta = std::fs::metadata(&resolved).ok();
    let key = (
        resolved.clone(),
        meta.as_ref().map_or(0, |m| m.len()),
        meta.as_ref().map_or(0, |m| m.mtime()),
    );
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((ref p, len, mtime, ok)) = *guard
        && *p == key.0
        && len == key.1
        && mtime == key.2
    {
        return if ok {
            Ok(())
        } else {
            bail!("AGY does not advertise --sandbox support; refusing to launch unsandboxed")
        };
    }
    let mut cmd = Command::new(&resolved);
    filter_env(&mut cmd);
    cmd.args(["acp", "--help"]);
    // AGY versions print help on either stream. Merge only this probe,
    // leaving protocol, model discovery and secret-bearing output separate.
    let (reader, writer) = io::pipe()?;
    let child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .spawn()?;
    drop(cmd);
    let (out, status) = read_bounded(
        child,
        reader,
        64 * 1024,
        Duration::from_secs(3),
        None,
        false,
    )
    .context("Failed to probe AGY sandbox capability (agy acp --help)")?;
    if !status.success() {
        bail!("AGY sandbox capability probe exited with {status}");
    }
    let text = String::from_utf8_lossy(&out);
    let ok = help_advertises_sandbox(&text);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((key.0, key.1, key.2, ok));
    }
    if !ok {
        bail!("AGY does not advertise --sandbox support; refusing to launch unsandboxed");
    }
    Ok(())
}

pub fn command() -> Result<Command> {
    let home = std::env::var_os("HOME").context("Missing HOME")?;
    let home_path = Path::new(&home);
    let local = home_path.join(".local/bin/agy");
    let bin = if is_executable_file(&local) {
        local
    } else {
        crate::backend::cli::find_binary("agy").unwrap_or_else(|| PathBuf::from("agy"))
    };
    let mut cmd = Command::new(bin);
    filter_env(&mut cmd);
    cmd.current_dir(app_dir()?).env("NO_COLOR", "1");
    Ok(cmd)
}

fn configure(cmd: &mut Command, auto_approve: bool, sandbox: bool) {
    cmd.args(["acp", "--agent", "droppy-chat"]);
    if crate::policy::requires_sandbox(crate::config::ProviderKind::Agy, sandbox, auto_approve) {
        cmd.arg("--sandbox");
    }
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

// Call only with an unreaped process-group leader. Keeping the leader unreaped
// reserves its PID until the last group signal, even if it exited before us.
struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        if let Some(group) = Pid::from_raw(self.0.id() as i32) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn reaper_sender() -> Option<&'static Sender<Child>> {
    static REAPER: OnceLock<Option<Sender<Child>>> = OnceLock::new();
    REAPER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Child>();
            std::thread::Builder::new()
                .name("droppy-reap".into())
                .spawn(move || {
                    while let Ok(child) = rx.recv() {
                        let guard = Reap(child);
                        std::thread::sleep(Duration::from_millis(40));
                        drop(guard);
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
}

pub fn terminate_group(child: Child, wait_inline: bool) {
    let guard = Reap(child);
    if let Some(group) = Pid::from_raw(guard.0.id() as i32) {
        let _ = kill_process_group(group, Signal::TERM);
    }
    if wait_inline {
        std::thread::sleep(Duration::from_millis(40));
        drop(guard);
    } else if let Some(tx) = reaper_sender() {
        // Move the unreaped child into the persistent reaper thread without
        // spawning a new OS thread per kill or blocking Drop.
        let guard = std::mem::ManuallyDrop::new(guard);
        let child = unsafe { std::ptr::read(&guard.0) };
        if let Err(err) = tx.send(child) {
            let recovered = Reap(err.0);
            drop(recovered);
        }
    } else {
        drop(guard);
    }
}

pub(crate) fn grow_zeroized(buf: &mut Vec<u8>, needed: usize, limit: usize) -> bool {
    if needed > limit {
        return false;
    }
    if needed > buf.capacity() {
        let new_cap = buf
            .capacity()
            .max(8192)
            .saturating_mul(2)
            .max(needed)
            .min(limit);
        let mut grown = Vec::with_capacity(new_cap);
        grown.extend_from_slice(buf);
        buf.zeroize();
        *buf = grown;
    }
    true
}

/// Run a subprocess with nonblocking stdout drained via `poll(2)` up to `limit` bytes.
pub fn run_stdout_bounded(cmd: Command, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    let (data, status) = collect_stdout(cmd, limit, timeout, None)?;
    if !status.success() {
        bail!("Command exited with {status}");
    }
    Ok(data)
}

pub fn collect_stdout_zeroized(
    cmd: Command,
    limit: usize,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(zeroize::Zeroizing<Vec<u8>>, std::process::ExitStatus)> {
    let (data, status) = collect_stdout_inner(cmd, limit, timeout, cancel, true)?;
    Ok((zeroize::Zeroizing::new(data), status))
}

pub fn collect_stdout(
    cmd: Command,
    limit: usize,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(Vec<u8>, std::process::ExitStatus)> {
    collect_stdout_inner(cmd, limit, timeout, cancel, false)
}

fn collect_stdout_inner(
    mut cmd: Command,
    limit: usize,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    wipe_on_drop: bool,
) -> Result<(Vec<u8>, std::process::ExitStatus)> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
    if cancelled() {
        bail!("Command cancelled before launch");
    }
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            terminate_group(child, false);
            bail!("Missing command stdout");
        }
    };
    read_bounded(child, stdout, limit, timeout, cancel, wipe_on_drop)
}

fn read_bounded(
    mut child: Child,
    mut stdout: impl Read + std::os::fd::AsFd,
    limit: usize,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    wipe_on_drop: bool,
) -> Result<(Vec<u8>, std::process::ExitStatus)> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
    if let Err(e) = fcntl_setfl(&stdout, OFlags::NONBLOCK) {
        terminate_group(child, false);
        return Err(e.into());
    }
    let mut data = zeroize::Zeroizing::new(Vec::new());
    let mut buf = zeroize::Zeroizing::new([0u8; 8192]);
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let now = std::time::Instant::now();
        if now >= deadline || cancelled() {
            let is_cancelled = cancelled();
            terminate_group(child, is_cancelled);
            if is_cancelled {
                bail!("Command cancelled");
            }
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
            match stdout.read(buf.as_mut_slice()) {
                Ok(0) => {
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(status)) => break status,
                            Ok(None) if !cancelled() && std::time::Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(3))
                            }
                            _ => {
                                let is_cancelled = cancelled();
                                terminate_group(child, is_cancelled);
                                if is_cancelled {
                                    bail!("Command cancelled");
                                }
                                bail!("Command failed to exit before deadline");
                            }
                        }
                    };
                    if !wipe_on_drop {
                        buf.zeroize();
                    }
                    return Ok((std::mem::take(&mut *data), status));
                }
                Ok(n) => {
                    let next_len = data.len().saturating_add(n);
                    if next_len > limit {
                        terminate_group(child, false);
                        bail!("Command output exceeded limit");
                    }
                    if wipe_on_drop && !grow_zeroized(&mut data, next_len, limit) {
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
    write_deadline: Option<std::time::Instant>,
    protocol: Protocol,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    pub title: String,
    pub detail: String,
    pub truncated_chars: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    AlwaysAllow,
    Deny,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionOutcome {
    Allowed,
    AlwaysAllowed,
    AllowedOnceUnscoped,
    Denied,
    Stale,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolInfo {
    pub verb: String,
    pub target: String,
    pub raw_command: String,
    pub args_preview: String,
}

fn compact_path_arg(raw: &str) -> String {
    let trimmed = raw
        .trim_matches(|c| matches!(c, '\'' | '"'))
        .trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return rest
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(rest)
            .to_owned();
    }
    if trimmed.starts_with('/') && !trimmed.contains(' ') {
        let mut parts = trimmed.rsplit('/').filter(|p| !p.is_empty());
        return match (parts.next(), parts.next()) {
            (Some(file), Some(dir)) => format!("{dir}/{file}"),
            (Some(file), None) => file.to_owned(),
            _ => trimmed.to_owned(),
        };
    }
    trimmed.to_owned()
}

/// Produce a concise, human-readable `(verb, target)` label for a tool call
/// or shell command without requiring an extra LLM call.
pub(crate) fn humanize_tool_label(raw_name: &str, target: &str) -> (String, String) {
    let name = raw_name.trim().to_ascii_lowercase();
    if name == "manage_task" || target.eq_ignore_ascii_case("run manage_task") {
        return ("Updated".into(), "task list".into());
    }
    let trimmed = target.trim();
    let lower = trimmed.to_ascii_lowercase();
    if name.contains("command") || name.contains("bash") || name.contains("exec") {
        // Strip leading `cd <dir> && ` prefixes to surface the meaningful command.
        let main = trimmed
            .rsplit("&&")
            .next()
            .map(str::trim)
            .unwrap_or(trimmed);
        let mut parts = main.split_whitespace();
        let bin = parts
            .next()
            .unwrap_or("")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let rest: Vec<&str> = parts.collect();
        match bin.as_str() {
            "find" => {
                let dir = rest
                    .first()
                    .filter(|s| !s.starts_with('-'))
                    .map(|s| compact_path_arg(s))
                    .unwrap_or_else(|| "files".into());
                let pat = rest.windows(2).find_map(|w| {
                    matches!(w[0], "-name" | "-iname")
                        .then(|| w[1].trim_matches(|c| matches!(c, '\'' | '"' | '*')))
                        .filter(|s| !s.is_empty())
                });
                let desc = match pat {
                    Some(p) => format!("{dir} for {p}"),
                    None => dir,
                };
                return ("Searched".into(), desc);
            }
            "rg" | "grep" | "ag" | "ack" => {
                let pat = rest
                    .iter()
                    .find(|s| !s.starts_with('-'))
                    .map(|s| s.trim_matches(|c| matches!(c, '\'' | '"')))
                    .unwrap_or("text");
                return ("Searched".into(), pat.to_owned());
            }
            "ls" | "tree" | "eza" | "exa" => {
                let dir = rest
                    .iter()
                    .find(|s| !s.starts_with('-'))
                    .map(|s| compact_path_arg(s))
                    .unwrap_or_else(|| "directory".into());
                return ("Listed".into(), dir);
            }
            "cat" | "head" | "tail" | "bat" | "sed" => {
                let file = rest
                    .iter()
                    .rev()
                    .find(|s| !s.starts_with('-'))
                    .map(|s| compact_path_arg(s))
                    .unwrap_or_else(|| "file".into());
                return ("Read".into(), file);
            }
            "cargo" => match rest.first().copied().unwrap_or("") {
                "test" => return ("Ran".into(), "tests".into()),
                "clippy" => return ("Checked".into(), "lints".into()),
                "build" => return ("Built".into(), "project".into()),
                "fmt" => return ("Formatted".into(), "code".into()),
                sub if !sub.is_empty() => return ("Ran".into(), format!("cargo {sub}")),
                _ => return ("Ran".into(), "cargo".into()),
            },
            "git" => match rest.first().copied().unwrap_or("") {
                "status" => return ("Checked".into(), "git status".into()),
                "diff" => return ("Reviewed".into(), "git diff".into()),
                "log" => return ("Checked".into(), "git log".into()),
                "commit" => return ("Committed".into(), "changes".into()),
                "push" => return ("Pushed".into(), "to remote".into()),
                "pull" => return ("Pulled".into(), "from remote".into()),
                sub if !sub.is_empty() => return ("Ran".into(), format!("git {sub}")),
                _ => return ("Ran".into(), "git".into()),
            },
            _ => {}
        }
    }
    let verb = if name.contains("read") || name.contains("view") {
        "Read"
    } else if name.contains("edit") || name.contains("replace") {
        "Edited"
    } else if name.contains("write") || name.contains("create") {
        "Wrote"
    } else if name.contains("search") || name.contains("grep") || name.contains("find") {
        "Searched"
    } else if name.contains("command") || name.contains("bash") || name.contains("exec") {
        "Ran"
    } else if name.contains("fetch") || name.contains("url") {
        "Fetched"
    } else if lower.starts_with("read") {
        "Read"
    } else if lower.starts_with("edit") || lower.starts_with("update") {
        "Edited"
    } else if lower.starts_with("run") || lower.starts_with("exec") {
        "Ran"
    } else if lower.starts_with("search") || lower.starts_with("find") || lower.starts_with("grep")
    {
        "Searched"
    } else if lower.starts_with("write") || lower.starts_with("create") {
        "Wrote"
    } else {
        "Used"
    };
    (verb.into(), compact_path_arg(trimmed))
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Conversation(String),
    Delta(String),
    Tool,
    ToolInfo(ToolInfo),
    ToolFailed,
    ToolDone,
    Permission(PermissionRequest),
    Done,
    Refused,
    Cancelled,
    Failed(String),
    End(String),
}

impl Job {
    pub fn start(
        model: &str,
        conversation: Option<&str>,
        auto_approve: bool,
        sandbox: bool,
    ) -> Result<Self> {
        if !crate::models::validate_id(model) {
            bail!("Invalid model identifier");
        }
        let mut cmd = command()?;
        if crate::policy::requires_sandbox(crate::config::ProviderKind::Agy, sandbox, auto_approve)
        {
            verify_sandbox_capability(Path::new(cmd.get_program()))?;
        }
        configure(&mut cmd, auto_approve, sandbox);
        let dir = cmd
            .get_current_dir()
            .context("Missing workspace")?
            .to_path_buf();
        let mut job = Self::launch(cmd)?;
        job.protocol = Protocol::start(model, conversation, dir, &mut job.unsent)?;
        job.flush()?;
        Ok(job)
    }
    pub(crate) fn launch(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not launch AGY")?;
        let input = match child.stdin.take() {
            Some(s) => s,
            None => {
                terminate_group(child, false);
                bail!("Missing AGY stdin");
            }
        };
        let output = match child.stdout.take() {
            Some(s) => s,
            None => {
                drop(input);
                terminate_group(child, false);
                bail!("Missing AGY stdout");
            }
        };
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
            write_deadline: None,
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
    pub fn kill_async(mut self) {
        self.unsent.zeroize();
        if let Some(child) = self.child.take() {
            terminate_group(child, false);
        }
    }
    pub fn shutdown(mut self) {
        // Never finish sending a partially written prompt just to cancel it.
        if !self.pending() && matches!(self.protocol.cancel(&mut self.unsent), Ok(true)) {
            let until = std::time::Instant::now() + Duration::from_millis(350);
            'wait: while std::time::Instant::now() < until {
                if self.flush().is_err() {
                    break;
                }
                for event in self.read() {
                    match event {
                        Event::Cancelled | Event::End(_) | Event::Failed(_) | Event::Done => {
                            break 'wait;
                        }
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Runs on the droppy-stop background thread; await bounded TERM->KILL
        // escalation before returning from final shutdown. (Drop/kill_async use false.)
        if let Some(child) = self.child.take() {
            terminate_group(child, true);
        }
    }
    pub fn has_always_allow(&self) -> bool {
        self.protocol.has_always_allow()
    }
    pub fn always_allow_count(&self) -> usize {
        self.protocol.always_allow_count()
    }
    pub fn revoke_always_allow(&mut self) {
        self.protocol.revoke_always_allow();
    }
    pub fn set_permission_timeout(&mut self, timeout: Duration) {
        self.protocol.set_permission_timeout(timeout);
    }
    pub fn pending(&self) -> bool {
        !self.unsent.is_empty()
    }
    pub fn timeout(&self) -> Option<Duration> {
        let now = std::time::Instant::now();
        let write_rem = self
            .write_deadline
            .map(|d| d.saturating_duration_since(now));
        [self.protocol.timeout(), write_rem]
            .into_iter()
            .flatten()
            .min()
    }
    pub fn send(&mut self, prompt: &str) -> Result<()> {
        self.protocol.submit(prompt, None, &mut self.unsent)?;
        self.flush()
    }
    pub fn send_with_image(
        &mut self,
        prompt: &str,
        image: zeroize::Zeroizing<String>,
    ) -> Result<()> {
        self.protocol
            .submit(prompt, Some(image), &mut self.unsent)?;
        self.flush()
    }
    pub fn respond_permission(
        &mut self,
        decision: PermissionDecision,
    ) -> Result<PermissionOutcome> {
        let outcome = self
            .protocol
            .respond_permission(decision, &mut self.unsent)?;
        if outcome != PermissionOutcome::Stale {
            self.flush()?;
        }
        Ok(outcome)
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
                        if self.unsent.capacity() > 64 * 1024 {
                            self.unsent.shrink_to(4096);
                        }
                        self.write_deadline = None;
                    } else if self.offset >= self.unsent.len() / 2 {
                        // Compact geometrically. Moving the entire remaining screenshot
                        // every 64 KiB makes a backpressured send quadratic.
                        let rem = self.unsent.len() - self.offset;
                        self.unsent.copy_within(self.offset.., 0);
                        self.unsent[rem..].zeroize();
                        self.unsent.truncate(rem);
                        self.offset = 0;
                    }
                    if self.pending() {
                        self.write_deadline.get_or_insert_with(|| {
                            std::time::Instant::now() + Duration::from_secs(30)
                        });
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.write_deadline
                        .get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(30));
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        if !self.pending() {
            self.write_deadline = None;
        }
        Ok(())
    }
    pub fn read(&mut self) -> Vec<Event> {
        let mut batch = Vec::new();
        if let Err(e) = self.read_batch(&mut batch) {
            batch.push(Event::End(format!("{e:#}")));
        }
        batch
    }

    fn read_batch(&mut self, events: &mut Vec<Event>) -> Result<()> {
        self.protocol.poll(&mut self.unsent, events);
        if !events.is_empty() {
            let _ = self.flush();
            return Ok(());
        }
        if self.timeout() == Some(Duration::ZERO) {
            bail!("AGY timed out");
        }
        self.drain_stderr();
        let mut buf = [0; 16384];
        // Bound work per dispatch so a burst of tool output cannot starve Wayland.
        for _ in 0..16 {
            match self.output.read(&mut buf) {
                Ok(0) => {
                    if !self.partial.is_empty() {
                        self.protocol
                            .receive(&self.partial, &mut self.unsent, events)?;
                    }
                    self.drain_stderr();
                    let reason =
                        crate::config::sanitize_label(String::from_utf8_lossy(&self.stderr).trim());
                    events.push(Event::End(if reason.is_empty() {
                        "AGY closed before replying.".into()
                    } else {
                        reason
                    }));
                    return Ok(());
                }
                Ok(n) => {
                    for part in buf[..n].split_inclusive(|c| *c == b'\n') {
                        if self.partial.len().saturating_add(part.len()) > MAX_EVENT_BYTES {
                            bail!("Oversized AGY event")
                        }
                        self.partial.extend_from_slice(part);
                        if part.ends_with(b"\n") {
                            self.protocol
                                .receive(&self.partial, &mut self.unsent, events)?;
                            self.partial.clear();
                            if self.partial.capacity() > 64 * 1024 {
                                self.partial.shrink_to(4096);
                            }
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
        Ok(())
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.unsent.zeroize();
        if let Some(child) = self.child.take() {
            terminate_group(child, false);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_requires_agent_definition() {
        let dir = tempfile::tempdir().unwrap();
        assert!(workspace(dir.path()).is_err());
        let path = dir.path().join(".agents/agents");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("droppy-chat.md"), "synthetic").unwrap();
        assert_eq!(
            workspace(dir.path()).unwrap(),
            dir.path().canonicalize().unwrap()
        );
    }
    #[test]
    fn malformed_tail_preserves_previous_events() {
        let mut cmd = Command::new("printf");
        cmd.arg("%s\n")
            .arg(r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#)
            .arg(r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"ok"}}"#)
            .arg("{bad");
        let mut job = Job::launch(cmd).unwrap();
        job.protocol = Protocol::start("model", None, "/tmp".into(), &mut job.unsent).unwrap();
        job.child.take().unwrap().wait().unwrap();
        let events = job.read();
        assert!(matches!(events.as_slice(), [Event::Conversation(id),Event::End(_)] if id == "ok"));
    }
    #[test]
    fn arguments() {
        let mut cmd = Command::new("agy");
        configure(&mut cmd, false, true);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["acp", "--agent", "droppy-chat", "--sandbox"]);
        let mut cmd = Command::new("agy");
        configure(&mut cmd, true, true);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args,
            [
                "acp",
                "--agent",
                "droppy-chat",
                "--sandbox",
                "--dangerously-skip-permissions"
            ]
        );
        let mut cmd = Command::new("agy");
        configure(&mut cmd, false, false);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["acp", "--agent", "droppy-chat"]);
        let mut cmd = Command::new("agy");
        configure(&mut cmd, true, false);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args,
            [
                "acp",
                "--agent",
                "droppy-chat",
                "--sandbox",
                "--dangerously-skip-permissions"
            ]
        );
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
        assert!(Job::start("--dangerously-skip-permissions", None, false, true).is_err());
        assert!(Job::start("", None, false, true).is_err());
    }
    #[test]
    fn bounds_stderr_tail() {
        let mut mock = Command::new("/usr/bin/sh");
        mock.args(["-c", "printf '%0.sX' $(seq 1 6000) >&2"]);
        let mut job = Job::launch(mock).unwrap();
        let mut events = vec![];
        for _ in 0..100 {
            events.extend(job.read());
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
        let mut job = Job::start(model, None, false, true).unwrap();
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
            zeroize::Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(jpg)),
        )
        .unwrap();
        let mut id = None;
        for i in 0..2 {
            let mut answer = String::new();
            'read: loop {
                for event in job.read() {
                    match event {
                        Event::Conversation(s) => id = Some(s),
                        Event::Delta(s) => answer.push_str(&s),
                        Event::Done => break 'read,
                        Event::Failed(e) | Event::End(e) => panic!("{e}"),
                        _ => {}
                    }
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let answer = answer.to_lowercase();
            let last = ["magenta", "pink", "purple"]
                .into_iter()
                .filter_map(|name| answer.find(name))
                .min()
                .unwrap();
            let middle = answer.find("yellow").unwrap();
            assert!(
                answer.find("blue").unwrap() < middle && middle < last,
                "{answer}"
            );
            if i == 0 {
                drop(job);
                job = Job::start(model, Some(id.as_deref().unwrap()), false, true).unwrap();
                job.send("Repeat the three colors from your previous answer in order. No tools.")
                    .unwrap();
            }
        }
    }

    #[test]
    fn scripted_peer_receives_permission_decision() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("decision");
        let mut cmd = Command::new("sh");
        cmd.current_dir(dir.path()).args(["-ec", r#"
            read -r init
            echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}'
            read -r new
            echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}'
            read -r model
            echo '{"jsonrpc":"2.0","id":3,"result":{}}'
            read -r prompt
            echo '{"jsonrpc":"2.0","id":"9","method":"session/request_permission","params":{"sessionId":"s","toolCall":{"name":"run_command","rawInput":{"CommandLine":"df -h"}},"options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]}}'
            read -r decision
            echo "$decision" >decision
            echo '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
        "#]);
        let mut job = Job::launch(cmd).unwrap();
        job.protocol = Protocol::start("model", None, dir.path().into(), &mut job.unsent).unwrap();
        job.send("synthetic").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut events = Vec::new();
        while !events.iter().any(|e| matches!(e, Event::Permission(_))) {
            assert!(std::time::Instant::now() < deadline);
            events.extend(job.read());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Permission(PermissionRequest { title, detail, truncated_chars: None })
                if title == "Run command" && detail == "df -h"
        )));
        assert_eq!(
            job.respond_permission(PermissionDecision::Allow).unwrap(),
            PermissionOutcome::Allowed
        );
        while !events.iter().any(|e| matches!(e, Event::Done)) {
            assert!(std::time::Instant::now() < deadline);
            events.extend(job.read());
            std::thread::sleep(Duration::from_millis(5));
        }
        let decision: serde_json::Value =
            serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
        assert_eq!(decision["id"], "9");
        assert_eq!(decision["result"]["outcome"]["optionId"], "allow");
    }

    #[test]
    fn scripted_peer_receives_cancel_before_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("cancel");
        let mut cmd = Command::new("sh");
        cmd.current_dir(dir.path()).args(["-ec",r#"
            read -r init
            echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}'
            read -r resume
            case "$resume" in *session/resume*) ;; *) exit 2;; esac
            echo '{"jsonrpc":"2.0","id":2,"result":{}}'
            read -r model
            echo '{"jsonrpc":"2.0","id":3,"result":{}}'
            read -r prompt
            echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"tool_call"}}}'
            read -r cancel
            echo "$cancel" >cancel
            echo '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"cancelled"}}'
        "#]);
        let mut job = Job::launch(cmd).unwrap();
        job.protocol =
            Protocol::start("model", Some("s"), dir.path().into(), &mut job.unsent).unwrap();
        job.send("synthetic").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !job.read().contains(&Event::Tool) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        job.shutdown();
        let msg: serde_json::Value =
            serde_json::from_slice(&std::fs::read(marker).unwrap()).unwrap();
        assert_eq!(msg["method"], "session/cancel");
        assert_eq!(msg["params"]["sessionId"], "s");
    }

    #[test]
    fn resolve_app_dir_finds_prefix_share_and_rejects_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("bin/droppy");
        let agent = tmp
            .path()
            .join("share/droppy/.agents/agents/droppy-chat.md");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert!(
            resolve_app_dir(&exe).is_err()
                || std::fs::metadata("/usr/share/droppy/.agents/agents/droppy-chat.md").is_ok()
        );
        std::fs::create_dir_all(agent.parent().unwrap()).unwrap();
        std::fs::write(&agent, "agent").unwrap();
        let resolved = resolve_app_dir(&exe).unwrap();
        assert_eq!(
            resolved,
            tmp.path().join("share/droppy").canonicalize().unwrap()
        );
    }

    #[test]
    fn sandbox_probe_accepts_either_help_stream_and_checks_exit_status() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (index, (script, ok)) in [
            ("echo --sandbox", true),
            ("echo --sandbox >&2", true),
            ("echo --sandbox-disabled >&2", false),
            ("echo --sandbox >&2; exit 1", false),
        ]
        .into_iter()
        .enumerate()
        {
            let bin = dir.path().join(format!("agy-{index}"));
            std::fs::write(&bin, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(verify_sandbox_capability(&bin).is_ok(), ok, "{script}");
        }
    }

    #[test]
    fn sandbox_probe_invalidates_cache_when_binary_changes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("agy-upgrade");
        std::fs::write(&bin, "#!/bin/sh\necho --sandbox\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(verify_sandbox_capability(&bin).is_ok());
        // Replace with a longer script that drops --sandbox so (len, mtime) changes.
        std::fs::write(&bin, "#!/bin/sh\necho --sandbox-removed-in-downgrade\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(verify_sandbox_capability(&bin).is_err());
        assert_eq!(resolve_bin_path(&bin), bin);
    }

    #[test]
    fn help_advertises_sandbox_parses_flag_tokens() {
        assert!(help_advertises_sandbox("  --sandbox   Run in a sandbox\n"));
        assert!(help_advertises_sandbox("Usage: agy [--sandbox]\n"));
        assert!(!help_advertises_sandbox("  --sandbox-disabled  no\n"));
        assert!(!help_advertises_sandbox("Usage: agy acp\n"));
    }

    #[test]
    fn dropping_sleeping_agy_job_returns_quickly() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exec sleep 10"]);
        let job = Job::launch(cmd).unwrap();
        let start = std::time::Instant::now();
        drop(job);
        assert!(
            start.elapsed() < Duration::from_millis(15),
            "Job::drop stalled for {:?}",
            start.elapsed()
        );
    }
}
