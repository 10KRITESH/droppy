// OS keyring wrapper using libsecret's `secret-tool` (no shell, no new crates).
// Secrets are strictly passed via stdin and kept in Zeroizing buffers.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const SERVICE_VALUE: &str = "droppy";
const MAX_SECRET_BYTES: usize = 4096;
const MAX_STDERR_BYTES: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
const ALLOWED_ENV: &[&str] = &[
    "HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "PATH",
    "LANG",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStatus {
    Configured,
    Absent,
    Unavailable,
    Timeout,
}

impl KeyStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Configured => "configured",
            Self::Absent => "absent",
            Self::Unavailable => "unavailable",
            Self::Timeout => "timeout",
        }
    }

    pub const fn is_configured(self) -> bool {
        matches!(self, Self::Configured)
    }
}

#[derive(Debug)]
struct TimeoutError(&'static str);

impl std::fmt::Display for TimeoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for TimeoutError {}

fn classify_exit_code(code: Option<i32>, has_secret: bool, stderr: &[u8]) -> KeyStatus {
    match code {
        Some(0) if has_secret => KeyStatus::Configured,
        Some(0) => KeyStatus::Absent,
        // `secret-tool lookup` returns exit 1 with empty stderr when no item matches,
        // and exit 1 with a diagnostic on stderr when D-Bus / the keyring service is unreachable or locked.
        Some(1) if stderr.iter().all(u8::is_ascii_whitespace) => KeyStatus::Absent,
        _ => KeyStatus::Unavailable,
    }
}

fn format_stderr(stderr: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr);
    crate::config::sanitize_label(&raw)
        .chars()
        .take(160)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn set_nonblocking_fd<Fd: rustix::fd::AsFd>(fd: &Fd) -> Result<()> {
    let flags = fcntl_getfl(fd)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
    Ok(())
}

fn classify_lookup_error(err: &anyhow::Error) -> KeyStatus {
    if err.is::<TimeoutError>() {
        KeyStatus::Timeout
    } else {
        KeyStatus::Unavailable
    }
}

enum LookupRaw {
    MissingTool,
    Completed(Zeroizing<Vec<u8>>, Vec<u8>, std::process::ExitStatus),
}

fn validate_secret(secret: &str) -> Result<()> {
    if secret.is_empty() {
        bail!("Secret cannot be empty");
    }
    if secret.len() > MAX_SECRET_BYTES {
        bail!("Secret exceeds {MAX_SECRET_BYTES} bytes");
    }
    if secret.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n')) {
        bail!("Secret cannot contain NUL or newline characters");
    }
    Ok(())
}

fn secret_tool_cmd() -> Command {
    let mut cmd = Command::new("secret-tool");
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if let Some(name) = k.to_str()
            && (ALLOWED_ENV.contains(&name) || name.starts_with("LC_"))
        {
            cmd.env(k, v);
        }
    }
    cmd
}

fn write_stdin_bounded(child: &mut Child, data: &[u8], deadline: Instant) -> Result<()> {
    let mut stdin = child.stdin.take().context("Missing secret-tool stdin")?;
    set_nonblocking_fd(&stdin)?;
    let mut offset = 0;
    while offset < data.len() {
        if Instant::now() >= deadline {
            bail!("Timed out writing to secret-tool");
        }
        match stdin.write(&data[offset..]) {
            Ok(0) => bail!("secret-tool closed stdin unexpectedly"),
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    drop(stdin);
    Ok(())
}

fn wait_with_stdout_zeroized(
    mut child: Child,
    deadline: Instant,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<(Zeroizing<Vec<u8>>, Vec<u8>, std::process::ExitStatus)> {
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing secret-tool stdout");
        }
    };
    let mut stderr = child.stderr.take();
    if let Err(e) = set_nonblocking_fd(&stdout) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    if let Some(ref err_pipe) = stderr {
        let _ = set_nonblocking_fd(err_pipe);
    }
    let mut out = Zeroizing::new(Vec::new());
    let mut err_buf = Vec::new();
    let mut chunk = Zeroizing::new([0u8; 1024]);
    loop {
        let now = Instant::now();
        if cancel.load(Ordering::Acquire) {
            crate::agy::terminate_group(child, true);
            bail!("Key lookup cancelled");
        }
        if now >= deadline {
            crate::agy::terminate_group(child, true);
            return Err(TimeoutError("secret-tool timed out").into());
        }
        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, false);
        let rem = deadline.saturating_duration_since(now);
        let ts = Timespec::try_from(rem.min(Duration::from_millis(50))).ok();
        let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => {
                crate::agy::terminate_group(child, true);
                return Err(e.into());
            }
            Ok(0) => continue,
            Ok(_) => {}
        }
        loop {
            match stdout.read(chunk.as_mut_slice()) {
                Ok(0) => {
                    let status = loop {
                        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, false);
                        match child.try_wait() {
                            Ok(Some(status)) => break status,
                            Ok(None)
                                if Instant::now() < deadline && !cancel.load(Ordering::Acquire) =>
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            _ => {
                                crate::agy::terminate_group(child, true);
                                if cancel.load(Ordering::Acquire) {
                                    bail!("Key lookup cancelled");
                                }
                                return Err(
                                    TimeoutError("secret-tool timed out waiting to exit").into()
                                );
                            }
                        }
                    };
                    crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, false);
                    return Ok((out, err_buf, status));
                }
                Ok(n) => {
                    let needed = out.len().saturating_add(n);
                    if !crate::agy::grow_zeroized(&mut out, needed, limit) {
                        crate::agy::terminate_group(child, true);
                        bail!("secret-tool output exceeded limit");
                    }
                    out.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    crate::agy::terminate_group(child, true);
                    return Err(e.into());
                }
            }
        }
    }
}

fn wait_no_output(
    mut child: Child,
    deadline: Instant,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    let mut stderr = child.stderr.take();
    if let Some(ref err_pipe) = stderr {
        let _ = set_nonblocking_fd(err_pipe);
    }
    let mut err_buf = Vec::new();
    loop {
        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, false);
        match child.try_wait() {
            Ok(Some(status)) => {
                crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, false);
                return Ok((status, err_buf));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                crate::agy::terminate_group(child, true);
                bail!("secret-tool timed out");
            }
            Err(e) => {
                crate::agy::terminate_group(child, true);
                return Err(e.into());
            }
        }
    }
}

fn parse_lookup_output(mut raw: Zeroizing<Vec<u8>>) -> Result<Option<Zeroizing<String>>> {
    if raw.ends_with(b"\n") {
        raw.pop();
    }
    if raw.ends_with(b"\r") {
        raw.pop();
    }
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > MAX_SECRET_BYTES {
        bail!("Stored secret exceeds {MAX_SECRET_BYTES} bytes");
    }
    let bytes = std::mem::take(&mut *raw);
    match String::from_utf8(bytes) {
        Ok(s) => {
            let s = Zeroizing::new(s);
            validate_secret(&s)?;
            Ok(Some(s))
        }
        Err(err) => {
            let mut bad = err.into_bytes();
            bad.zeroize();
            bail!("Stored secret is not valid UTF-8");
        }
    }
}

fn run_lookup(key_name: &str, cancel: &AtomicBool) -> Result<LookupRaw> {
    if cancel.load(Ordering::Acquire) {
        bail!("Key lookup cancelled");
    }
    crate::config::validate_key_name(key_name).map_err(|e| anyhow::anyhow!(e))?;
    let mut cmd = secret_tool_cmd();
    cmd.args(["lookup", "service", SERVICE_VALUE, "key", key_name])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LookupRaw::MissingTool),
        Err(e) => return Err(e).context("Failed to launch secret-tool"),
    };
    let deadline = Instant::now() + TIMEOUT;
    let (raw, stderr, status) =
        wait_with_stdout_zeroized(child, deadline, MAX_SECRET_BYTES + 2, cancel)?;
    Ok(LookupRaw::Completed(raw, stderr, status))
}

pub fn status(key_name: &str) -> KeyStatus {
    match run_lookup(key_name, &AtomicBool::new(false)) {
        Ok(LookupRaw::MissingTool) => KeyStatus::Unavailable,
        Ok(LookupRaw::Completed(raw, stderr, exit)) => {
            if !exit.success() {
                return classify_exit_code(exit.code(), false, &stderr);
            }
            match parse_lookup_output(raw) {
                Ok(Some(_)) => classify_exit_code(exit.code(), true, &stderr),
                Ok(None) => classify_exit_code(exit.code(), false, &stderr),
                Err(err) => classify_lookup_error(&err),
            }
        }
        Err(err) => classify_lookup_error(&err),
    }
}

pub fn lookup_cancellable(
    key_name: &str,
    cancel: &AtomicBool,
) -> Result<Option<Zeroizing<String>>> {
    match run_lookup(key_name, cancel)? {
        LookupRaw::MissingTool => Ok(None),
        LookupRaw::Completed(raw, stderr, exit) => {
            if !exit.success() {
                if classify_exit_code(exit.code(), false, &stderr) == KeyStatus::Absent {
                    return Ok(None);
                }
                let detail = format_stderr(&stderr);
                if detail.is_empty() {
                    bail!("secret-tool lookup failed ({exit})");
                }
                bail!("secret-tool lookup failed: {detail}");
            }
            parse_lookup_output(raw)
        }
    }
}

pub fn store(key_name: &str, secret: &str) -> Result<()> {
    crate::config::validate_key_name(key_name).map_err(|e| anyhow::anyhow!(e))?;
    validate_secret(secret)?;
    let label = format!("droppy API key ({key_name})");
    let mut cmd = secret_tool_cmd();
    cmd.args([
        "store",
        "--label",
        &label,
        "service",
        SERVICE_VALUE,
        "key",
        key_name,
    ])
    .process_group(0)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            bail!("secret-tool is not installed (install libsecret)")
        }
        Err(e) => return Err(e).context("Failed to launch secret-tool"),
    };
    let deadline = Instant::now() + TIMEOUT;
    if let Err(e) = write_stdin_bounded(&mut child, secret.as_bytes(), deadline) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    let (status, stderr) = wait_no_output(child, deadline)?;
    if !status.success() {
        let detail = format_stderr(&stderr);
        if detail.is_empty() {
            bail!("secret-tool store failed ({status})");
        }
        bail!("secret-tool store failed: {detail}");
    }
    Ok(())
}

pub fn clear(key_name: &str) -> Result<()> {
    crate::config::validate_key_name(key_name).map_err(|e| anyhow::anyhow!(e))?;
    let mut cmd = secret_tool_cmd();
    cmd.args(["clear", "service", SERVICE_VALUE, "key", key_name])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            bail!("secret-tool is not installed (install libsecret)")
        }
        Err(e) => return Err(e).context("Failed to launch secret-tool"),
    };
    let deadline = Instant::now() + TIMEOUT;
    let (status, stderr) = wait_no_output(child, deadline)?;
    if !status.success() {
        let detail = format_stderr(&stderr);
        if detail.is_empty() {
            bail!("secret-tool clear failed ({status})");
        }
        bail!("secret-tool clear failed: {detail}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_key_names() {
        for bad in ["", "-foo", ".hidden", "a/b", "a b", "bad$name"] {
            assert!(
                lookup_cancellable(bad, &AtomicBool::new(false)).is_err(),
                "lookup should reject {bad:?}"
            );
            assert!(
                store(bad, "sk-test").is_err(),
                "store should reject {bad:?}"
            );
            assert!(clear(bad).is_err(), "clear should reject {bad:?}");
            assert_eq!(status(bad), KeyStatus::Unavailable);
        }
        let too_long = "a".repeat(65);
        assert!(lookup_cancellable(&too_long, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn rejects_invalid_secrets() {
        assert!(validate_secret("").is_err());
        assert!(validate_secret("abc\ndef").is_err());
        assert!(validate_secret("abc\rdef").is_err());
        assert!(validate_secret("abc\0def").is_err());
        assert!(validate_secret(&"x".repeat(MAX_SECRET_BYTES + 1)).is_err());
        assert!(validate_secret("sk-valid-key_123").is_ok());
        assert!(validate_secret(&"x".repeat(MAX_SECRET_BYTES)).is_ok());
        assert!(store("openai", "").is_err());
        assert!(store("openai", "sk-\nbad").is_err());
    }

    #[test]
    fn parse_lookup_trims_single_trailing_newline() {
        let out = parse_lookup_output(Zeroizing::new(b"sk-abc123\n".to_vec()))
            .unwrap()
            .unwrap();
        assert_eq!(&*out, "sk-abc123");
        assert!(
            parse_lookup_output(Zeroizing::new(b"\n".to_vec()))
                .unwrap()
                .is_none()
        );
        assert!(parse_lookup_output(Zeroizing::new(b"sk-a\nb\n".to_vec())).is_err());
    }

    #[test]
    fn env_filter_only_keeps_allowed_vars() {
        let cmd = secret_tool_cmd();
        for (k, _) in cmd.get_envs() {
            let name = k.to_str().unwrap_or("");
            assert!(
                ALLOWED_ENV.contains(&name) || name.starts_with("LC_"),
                "unexpected env var {name}"
            );
        }
    }

    #[test]
    fn classifies_key_status_exit_codes_and_errors() {
        assert_eq!(
            classify_exit_code(Some(0), true, b""),
            KeyStatus::Configured
        );
        assert_eq!(classify_exit_code(Some(0), false, b""), KeyStatus::Absent);
        assert_eq!(classify_exit_code(Some(1), false, b""), KeyStatus::Absent);
        assert_eq!(
            classify_exit_code(Some(1), false, b"  \n"),
            KeyStatus::Absent
        );
        assert_eq!(
            classify_exit_code(
                Some(1),
                false,
                b"secret-tool: Could not connect: No such file or directory"
            ),
            KeyStatus::Unavailable
        );
        assert_eq!(
            classify_exit_code(Some(2), false, b""),
            KeyStatus::Unavailable
        );
        assert_eq!(classify_exit_code(None, false, b""), KeyStatus::Unavailable);
        assert_eq!(format_stderr("err\u{202E}\nmsg".as_bytes()), "errmsg");

        let timeout_err: anyhow::Error = TimeoutError("secret-tool timed out").into();
        let other_err = anyhow::anyhow!("spawn failed");
        assert_eq!(classify_lookup_error(&timeout_err), KeyStatus::Timeout);
        assert_eq!(classify_lookup_error(&other_err), KeyStatus::Unavailable);

        assert!(KeyStatus::Configured.is_configured());
        assert!(!KeyStatus::Absent.is_configured());
        assert!(!KeyStatus::Unavailable.is_configured());
        assert!(!KeyStatus::Timeout.is_configured());
        assert_eq!(KeyStatus::Configured.as_str(), "configured");
        assert_eq!(KeyStatus::Absent.as_str(), "absent");
        assert_eq!(KeyStatus::Unavailable.as_str(), "unavailable");
        assert_eq!(KeyStatus::Timeout.as_str(), "timeout");
    }
}
