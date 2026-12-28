// OS keyring wrapper using libsecret's `secret-tool` (no shell, no new crates).
// Secrets are strictly passed via stdin and kept in Zeroizing buffers.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
};
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const SERVICE_VALUE: &str = "dropy";
const MAX_SECRET_BYTES: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(3);
const ALLOWED_ENV: &[&str] = &[
    "HOME",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "PATH",
    "LANG",
];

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
    fcntl_setfl(&stdin, OFlags::NONBLOCK)?;
    let mut offset = 0;
    while offset < data.len() {
        if Instant::now() >= deadline {
            bail!("Timed out writing to secret-tool");
        }
        match stdin.write(&data[offset..]) {
            Ok(0) => bail!("secret-tool closed stdin unexpectedly"),
            Ok(n) => offset += n,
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
) -> Result<(Zeroizing<Vec<u8>>, std::process::ExitStatus)> {
    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing secret-tool stdout");
        }
    };
    if let Err(e) = fcntl_setfl(&stdout, OFlags::NONBLOCK) {
        crate::agy::terminate_group(child, true);
        return Err(e.into());
    }
    let mut out = Zeroizing::new(Vec::new());
    let mut chunk = Zeroizing::new([0u8; 1024]);
    loop {
        let now = Instant::now();
        if now >= deadline {
            crate::agy::terminate_group(child, true);
            bail!("secret-tool timed out");
        }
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
                        match child.try_wait() {
                            Ok(Some(status)) => break status,
                            Ok(None) if Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            _ => {
                                crate::agy::terminate_group(child, true);
                                bail!("secret-tool timed out waiting to exit");
                            }
                        }
                    };
                    return Ok((out, status));
                }
                Ok(n) => {
                    let needed = out.len().saturating_add(n);
                    if !crate::agy::grow_zeroized(&mut out, needed, limit) {
                        crate::agy::terminate_group(child, true);
                        bail!("secret-tool output exceeded limit");
                    }
                    out.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    crate::agy::terminate_group(child, true);
                    return Err(e.into());
                }
            }
        }
    }
}

fn wait_no_output(mut child: Child, deadline: Instant) -> Result<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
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

pub fn exists(key_name: &str) -> bool {
    matches!(lookup(key_name), Ok(Some(_)))
}

pub fn lookup(key_name: &str) -> Result<Option<Zeroizing<String>>> {
    crate::config::validate_key_name(key_name).map_err(|e| anyhow::anyhow!(e))?;
    let mut cmd = secret_tool_cmd();
    cmd.args(["lookup", "service", SERVICE_VALUE, "key", key_name])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("Failed to launch secret-tool"),
    };
    let deadline = Instant::now() + TIMEOUT;
    let (raw, status) = wait_with_stdout_zeroized(child, deadline, MAX_SECRET_BYTES + 2)?;
    if !status.success() {
        if status.code() == Some(1) {
            return Ok(None);
        }
        bail!("secret-tool lookup failed ({status})");
    }
    parse_lookup_output(raw)
}

pub fn store(key_name: &str, secret: &str) -> Result<()> {
    crate::config::validate_key_name(key_name).map_err(|e| anyhow::anyhow!(e))?;
    validate_secret(secret)?;
    let label = format!("Dropy API key ({key_name})");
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
    .stderr(Stdio::null());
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
    let status = wait_no_output(child, deadline)?;
    if !status.success() {
        bail!("secret-tool store failed ({status})");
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
        .stderr(Stdio::null());
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            bail!("secret-tool is not installed (install libsecret)")
        }
        Err(e) => return Err(e).context("Failed to launch secret-tool"),
    };
    let deadline = Instant::now() + TIMEOUT;
    let status = wait_no_output(child, deadline)?;
    if !status.success() {
        bail!("secret-tool clear failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_key_names() {
        for bad in ["", "-foo", ".hidden", "a/b", "a b", "bad$name"] {
            assert!(lookup(bad).is_err(), "lookup should reject {bad:?}");
            assert!(
                store(bad, "sk-test").is_err(),
                "store should reject {bad:?}"
            );
            assert!(clear(bad).is_err(), "clear should reject {bad:?}");
            assert!(!exists(bad));
        }
        let too_long = "a".repeat(65);
        assert!(lookup(&too_long).is_err());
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
}
