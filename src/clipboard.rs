// Clipboard & URL helpers backed by wl-copy / wl-paste / xdg-open.
// Uses explicit argv (never shell interpolation) and bounded timeouts.
use std::{
    io::Write,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PASTE_BYTES: usize = 64 * 1024;
const PASTE_TIMEOUT: Duration = Duration::from_millis(500);
const COPY_TIMEOUT: Duration = Duration::from_millis(300);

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
    // wl-copy forks into the background to serve Wayland selection requests;
    // reap the wrapper with a short deadline so a hung helper never stalls UI.
    let deadline = Instant::now() + COPY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                crate::agy::terminate_group(child, false);
                break;
            }
        }
    }
    true
}

pub fn paste_text() -> Option<String> {
    let mut cmd = Command::new("wl-paste");
    cmd.args(["--no-newline", "--type", "text"]);
    let data = crate::agy::run_stdout_bounded(cmd, MAX_PASTE_BYTES, PASTE_TIMEOUT).ok()?;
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
