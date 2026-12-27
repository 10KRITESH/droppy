// Clipboard & URL helpers backed by wl-copy / wl-paste / xdg-open.
// Uses explicit argv (never shell interpolation) and bounded timeouts.
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PASTE_BYTES: usize = 64 * 1024;
const PASTE_TIMEOUT: Duration = Duration::from_millis(500);

pub fn copy_text(text: &str) -> bool {
    let Ok(mut child) = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    else {
        crate::log::line("clipboard: wl-copy failed to spawn");
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    // wl-copy forks into the background to serve Wayland selection requests; reap the wrapper.
    let _ = child.wait();
    true
}

pub fn paste_text() -> Option<String> {
    let mut child = Command::new("wl-paste")
        .args(["--no-newline", "--type", "text"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let _ = rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK);
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = Instant::now() + PASTE_TIMEOUT;
    loop {
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let take = MAX_PASTE_BYTES.saturating_sub(data.len()).min(n);
                data.extend_from_slice(&buf[..take]);
                if data.len() >= MAX_PASTE_BYTES {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    let status = child.wait().ok()?;
    if !status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&data);
    let cleaned: String = raw
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

pub fn is_safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(char::is_control)
}

pub fn open_url(url: &str) -> bool {
    if !is_safe_url(url) {
        return false;
    }
    let ok = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .is_ok();
    if !ok {
        crate::log::line("clipboard: xdg-open failed to spawn");
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation() {
        assert!(is_safe_url("https://example.com/path?a=1"));
        assert!(is_safe_url("http://localhost:8080"));
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("https://example.com/\nfoo"));
    }
}
