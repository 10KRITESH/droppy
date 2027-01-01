use crate::worker::Worker;
// Clipboard & URL helpers backed by wl-copy / wl-paste / xdg-open.
// Uses explicit argv (never shell interpolation). Copy/paste enforce bounded timeouts;
// URL openers are tracked in a bounded nonblocking reaper without killing detached browsers.
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_PASTE_BYTES: usize = 64 * 1024;
const MAX_PASTE_STDERR_BYTES: usize = 1024;
const PASTE_TIMEOUT: Duration = Duration::from_millis(500);
const COPY_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_OPENERS: usize = 16;

fn cancel_and_join<T: Send + 'static>(worker: &mut Option<Worker<T>>, cancel: &AtomicBool) {
    if let Some(worker) = worker.take() {
        cancel.store(true, Ordering::Relaxed);
        let _ = worker.join();
    }
}

pub enum Action {
    Copy,
    Selection,
    Cut(String, std::ops::Range<usize>),
    Block(usize, std::sync::Arc<str>),
}

pub enum CopyOutcome {
    Done(Action),
    Failed,
}

pub struct CopyJob {
    worker: Option<Worker<bool>>,
    cancel: Arc<AtomicBool>,
    action: Action,
}

impl CopyJob {
    pub fn ready(&self) -> Option<&std::os::unix::net::UnixStream> {
        self.worker.as_ref().map(|w| &w.ready)
    }

    pub fn cancel_and_join(mut self) {
        cancel_and_join(&mut self.worker, &self.cancel);
    }

    pub fn start(slot: &mut Option<Self>, text: &str, action: Action) -> Result<(), &'static str> {
        if slot.is_some() {
            return Err("Copy already in progress");
        }
        let text = text.to_owned();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker = Worker::spawn("droppy-copy", move || {
            copy_with(Command::new("wl-copy"), text.as_bytes(), &worker_cancel)
        })
        .map_err(|_| "Copy failed to start")?;
        *slot = Some(Self {
            worker: Some(worker),
            cancel,
            action,
        });
        Ok(())
    }

    pub fn finish(slot: &mut Option<Self>) -> Option<CopyOutcome> {
        if !slot.as_ref()?.worker.as_ref()?.is_finished() {
            return None;
        }
        let mut job = slot.take()?;
        let worker = job.worker.take()?;
        if worker.join().unwrap_or(false) {
            Some(CopyOutcome::Done(std::mem::replace(
                &mut job.action,
                Action::Copy,
            )))
        } else {
            crate::log::line("clipboard: copy failed");
            Some(CopyOutcome::Failed)
        }
    }
}

impl Drop for CopyJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn copy_with(mut command: Command, mut bytes: &[u8], cancel: &AtomicBool) -> bool {
    crate::desktop_filter_env(&mut command);
    if cancel.load(Ordering::Relaxed) {
        return false;
    }
    let Ok(mut child) = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + COPY_TIMEOUT;
    let Some(mut pipe) = child.stdin.take() else {
        crate::agy::terminate_group(child, false);
        return false;
    };
    let result = (|| -> anyhow::Result<bool> {
        rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK)?;
        while !bytes.is_empty() && Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
            match pipe.write(bytes) {
                Ok(0) => return Ok(false),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let wait = deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(20));
                    let timeout = rustix::event::Timespec {
                        tv_sec: wait.as_secs() as _,
                        tv_nsec: wait.subsec_nanos() as _,
                    };
                    let mut pfd = [rustix::event::PollFd::new(
                        &pipe,
                        rustix::event::PollFlags::OUT,
                    )];
                    match rustix::event::poll(&mut pfd, Some(&timeout)) {
                        Ok(_) | Err(rustix::io::Errno::INTR) => {}
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        drop(pipe);
        while bytes.is_empty() && Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(5));
            let timeout = rustix::event::Timespec {
                tv_sec: wait.as_secs() as _,
                tv_nsec: wait.subsec_nanos() as _,
            };
            let _ = rustix::event::poll(&mut [], Some(&timeout));
        }
        Ok(false)
    })();
    if matches!(result, Ok(true)) {
        return true;
    }
    // Only the wrapper belongs to this operation. A forked selection owner may still be serving.
    let _ = child.kill();
    let _ = child.wait();
    false
}

#[derive(Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    Text(String),
    Changed,
    Oversize,
    TooLarge,
    Empty,
    HelperMissing,
    Timeout,
    Failed,
}

pub struct PasteJob {
    worker: Option<Worker<PasteOutcome>>,
    cancel: Arc<AtomicBool>,
    draft: String,
    range: std::ops::Range<usize>,
}

impl PasteJob {
    pub fn ready(&self) -> Option<&std::os::unix::net::UnixStream> {
        self.worker.as_ref().map(|w| &w.ready)
    }

    pub fn cancel_and_join(mut self) {
        cancel_and_join(&mut self.worker, &self.cancel);
    }

    pub fn start(draft: &crate::ui::Draft) -> Result<Self, &'static str> {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker = Worker::spawn("droppy-paste", move || paste_text(&worker_cancel))
            .map_err(|_| "Paste failed to start")?;
        Ok(Self {
            worker: Some(worker),
            cancel,
            draft: draft.text.clone(),
            range: draft.range(),
        })
    }

    pub fn finish(slot: &mut Option<Self>, draft: &crate::ui::Draft) -> Option<PasteOutcome> {
        if !slot.as_ref()?.worker.as_ref()?.is_finished() {
            return None;
        }
        let mut job = slot.take()?;
        if draft.text != job.draft || draft.range() != job.range {
            return Some(PasteOutcome::Changed);
        }
        let worker = job.worker.take()?;
        let outcome = match worker.join() {
            Ok(outcome) => outcome,
            Err(_) => return Some(PasteOutcome::Failed),
        };
        match outcome {
            PasteOutcome::Text(text) => {
                if !draft.fits(&text) {
                    crate::log::line("clipboard: paste exceeds draft capacity");
                    return Some(PasteOutcome::Oversize);
                }
                Some(PasteOutcome::Text(text))
            }
            other => Some(other),
        }
    }
}

impl Drop for PasteJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn is_empty_clipboard_exit(status: std::process::ExitStatus, stderr: &[u8]) -> bool {
    if status.code() != Some(1) {
        return false;
    }
    let msg = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains("compositor")
        || trimmed.contains("failed to connect")
        || trimmed.contains("wayland_display")
    {
        return false;
    }
    trimmed.contains("nothing is copied")
        || trimmed.contains("no selection")
        || trimmed.contains("no suitable type")
        || trimmed.contains("clipboard is empty")
        || trimmed
            .find("selection")
            .is_some_and(|idx| trimmed[idx..].contains("is empty"))
}

fn paste_with(mut cmd: Command, cancel: &AtomicBool) -> PasteOutcome {
    crate::desktop_filter_env(&mut cmd);
    if cancel.load(Ordering::Relaxed) {
        return PasteOutcome::Changed;
    }
    let mut child = match cmd
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PasteOutcome::HelperMissing,
        Err(_) => return PasteOutcome::Failed,
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let Some(ref out_fd) = stdout else {
        crate::agy::terminate_group(child, false);
        return PasteOutcome::Failed;
    };
    if rustix::fs::fcntl_setfl(out_fd, rustix::fs::OFlags::NONBLOCK).is_err() {
        crate::agy::terminate_group(child, false);
        return PasteOutcome::Failed;
    }
    if let Some(ref err_fd) = stderr
        && rustix::fs::fcntl_setfl(err_fd, rustix::fs::OFlags::NONBLOCK).is_err()
    {
        crate::agy::terminate_group(child, false);
        return PasteOutcome::Failed;
    }

    let mut data = Vec::new();
    let mut err_buf = Vec::new();
    let mut buf = [0u8; 8192];
    let deadline = Instant::now() + PASTE_TIMEOUT;

    let status = loop {
        let now = Instant::now();
        if now >= deadline || cancel.load(Ordering::Relaxed) {
            let is_cancelled = cancel.load(Ordering::Relaxed);
            crate::agy::terminate_group(child, is_cancelled);
            return if is_cancelled {
                PasteOutcome::Changed
            } else {
                PasteOutcome::Timeout
            };
        }
        if stdout.is_none() && stderr.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    std::thread::sleep(Duration::from_millis(3));
                    continue;
                }
                Err(_) => {
                    crate::agy::terminate_group(child, false);
                    return PasteOutcome::Failed;
                }
            }
        }
        let rem = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(40));
        let ts = rustix::event::Timespec::try_from(rem).ok();
        let mut fds = Vec::with_capacity(2);
        if let Some(ref out) = stdout {
            fds.push(rustix::event::PollFd::new(
                out,
                rustix::event::PollFlags::IN,
            ));
        }
        if let Some(ref err) = stderr {
            fds.push(rustix::event::PollFd::new(
                err,
                rustix::event::PollFlags::IN,
            ));
        }
        match rustix::event::poll(&mut fds, ts.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => {
                crate::agy::terminate_group(child, false);
                return PasteOutcome::Failed;
            }
            Ok(0) => continue,
            Ok(_) => {}
        }
        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_PASTE_STDERR_BYTES, false);
        if let Some(ref mut out) = stdout {
            loop {
                match out.read(&mut buf) {
                    Ok(0) => {
                        stdout = None;
                        break;
                    }
                    Ok(n) => {
                        if data.len().saturating_add(n) > MAX_PASTE_BYTES {
                            crate::agy::terminate_group(child, false);
                            return PasteOutcome::TooLarge;
                        }
                        data.extend_from_slice(&buf[..n]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        crate::agy::terminate_group(child, false);
                        return PasteOutcome::Failed;
                    }
                }
            }
        }
    };

    if cancel.load(Ordering::Relaxed) {
        return PasteOutcome::Changed;
    }
    if !status.success() {
        if is_empty_clipboard_exit(status, &err_buf) {
            return PasteOutcome::Empty;
        }
        crate::log::line(&format!("clipboard: wl-paste exited with {status}"));
        return PasteOutcome::Failed;
    }
    let raw = String::from_utf8_lossy(&data);
    let cleaned = crate::config::sanitize_prose(&raw);
    if cleaned.is_empty() {
        PasteOutcome::Empty
    } else {
        PasteOutcome::Text(cleaned)
    }
}

fn paste_text(cancel: &AtomicBool) -> PasteOutcome {
    let mut cmd = Command::new("wl-paste");
    cmd.args(["--no-newline", "--type", "text"]);
    paste_with(cmd, cancel)
}

fn is_disallowed_url_char(c: char) -> bool {
    c.is_control()
        || c.is_whitespace()
        || matches!(
            c,
            '\\' | '"'
                | '\''
                | '`'
                | '\u{00AD}'
                | '\u{034F}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200D}'
                | '\u{2060}'..='\u{2064}'
                | '\u{FEFF}'
        )
        || crate::config::has_bidi_control(c)
}

pub fn is_safe_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    url.len() <= 2048
        && !url.chars().any(is_disallowed_url_char)
        && crate::config::web_host(rest.split(['/', '?', '#']).next().unwrap_or_default()).is_ok()
}

#[derive(Default)]
pub struct UrlOpener {
    active: Vec<Child>,
}

impl UrlOpener {
    pub fn has_active(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn reap(&mut self) {
        self.active
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }

    pub fn open(&mut self, url: &str) -> Result<(), &'static str> {
        if !is_safe_url(url) {
            return Err("Blocked unsafe link");
        }
        self.reap();
        if self.active.len() >= MAX_OPENERS {
            crate::log::line("clipboard: too many active xdg-open processes");
            return Err("Too many links opening; try again");
        }
        let mut cmd = Command::new("xdg-open");
        crate::desktop_filter_env(&mut cmd);
        let child = cmd
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        match child {
            Ok(child) => {
                self.active.push(child);
                Ok(())
            }
            Err(_) => {
                crate::log::line("clipboard: xdg-open failed to spawn");
                Err("Couldn’t open link")
            }
        }
    }
}

impl Drop for UrlOpener {
    fn drop(&mut self) {
        // Reap finished wrappers without killing detached browsers.
        self.reap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_requires_full_write_and_success() {
        let run = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            copy_with(cmd, &vec![42; 256 * 1024], &AtomicBool::new(false))
        };
        assert!(run("cat >/dev/null"));
        assert!(!run("cat >/dev/null; exit 1"));
        assert!(!run("exit 0"));
        assert!(!run("exec sleep 3"));
    }
    #[test]
    fn copy_job_cancel_and_join_stops_slow_worker() {
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker = Worker::spawn("test-copy-cancel", move || {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "exec sleep 5"]);
            copy_with(cmd, b"", &worker_cancel)
        })
        .unwrap();
        let job = CopyJob {
            worker: Some(worker),
            cancel,
            action: Action::Copy,
        };
        let start = Instant::now();
        job.cancel_and_join();
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn delayed_paste_requires_unchanged_draft() {
        let mut draft = crate::ui::Draft::default();
        let mut job = Some(PasteJob {
            worker: Some(Worker::spawn("test", || PasteOutcome::Text("old".into())).unwrap()),
            cancel: Arc::new(AtomicBool::new(false)),
            draft: String::new(),
            range: 0..0,
        });
        draft.insert("new");
        while job.is_some() {
            if let Some(outcome) = PasteJob::finish(&mut job, &draft) {
                assert_eq!(outcome, PasteOutcome::Changed);
            }
            std::thread::yield_now();
        }
        assert_eq!(draft.text, "new");
        assert!(!draft.fits(&"a".repeat(8192)));
    }
    #[test]
    fn url_validation() {
        assert!(is_safe_url("https://example.com/path?a=1"));
        assert!(is_safe_url("http://localhost:8080"));
        assert!(is_safe_url("https://[::1]:443/a?b=@"));
        for bad in [
            "https:///foo",
            "https://?q",
            "https://a@b",
            "http://a:99999",
            "https://a\\b",
            "https://a/\u{a0}",
            "http://[invalid]",
        ] {
            assert!(!is_safe_url(bad), "{bad}");
        }
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("https://example.com/\nfoo"));
        assert!(!is_safe_url("https://example.com/with space"));
        assert!(!is_safe_url("https://example.com/\tfoo"));
        assert!(!is_safe_url("https://example.com/\u{202E}gpj.exe"));
        assert!(!is_safe_url("https://example.com/\u{2066}foo\u{2069}"));
        for bad in [
            "https://example.com/a\u{200B}b",
            "https://example.com/a\u{200C}b",
            "https://example.com/a\u{200D}b",
            "https://example.com/a\u{2060}b",
            "https://example.com/a\u{FEFF}b",
            "https://example.com/a\u{00AD}b",
            "https://example.com/\"quoted\"",
            "https://example.com/'quoted'",
            "https://example.com/`cmd`",
        ] {
            assert!(!is_safe_url(bad), "expected reject for {bad:?}");
        }
    }
    #[test]
    fn paste_distinguishes_error_outcomes() {
        let cancel = AtomicBool::new(false);
        let missing = Command::new("/nonexistent/droppy-wl-paste-binary");
        assert_eq!(paste_with(missing, &cancel), PasteOutcome::HelperMissing);

        let mut slow = Command::new("sh");
        slow.args(["-c", "exec sleep 2"]);
        assert_eq!(paste_with(slow, &cancel), PasteOutcome::Timeout);

        let mut huge = Command::new("sh");
        huge.args(["-c", "head -c 70000 /dev/zero"]);
        assert_eq!(paste_with(huge, &cancel), PasteOutcome::TooLarge);

        let mut fail = Command::new("sh");
        fail.args(["-c", "echo 'Failed to connect to a compositor' >&2; exit 1"]);
        assert_eq!(paste_with(fail, &cancel), PasteOutcome::Failed);

        let mut fail2 = Command::new("sh");
        fail2.args(["-c", "exit 2"]);
        assert_eq!(paste_with(fail2, &cancel), PasteOutcome::Failed);

        let mut empty_exit1 = Command::new("sh");
        empty_exit1.args(["-c", "echo 'Nothing is copied' >&2; exit 1"]);
        assert_eq!(paste_with(empty_exit1, &cancel), PasteOutcome::Empty);

        let mut empty_silent1 = Command::new("sh");
        empty_silent1.args(["-c", "exit 1"]);
        assert_eq!(paste_with(empty_silent1, &cancel), PasteOutcome::Empty);

        let mut empty = Command::new("sh");
        empty.args(["-c", "printf ''"]);
        assert_eq!(paste_with(empty, &cancel), PasteOutcome::Empty);

        let mut ok = Command::new("sh");
        ok.args(["-c", "printf 'hello'"]);
        assert_eq!(paste_with(ok, &cancel), PasteOutcome::Text("hello".into()));
    }
    #[test]
    fn empty_clipboard_exit_classification() {
        use std::os::unix::process::ExitStatusExt;
        let code = |c| std::process::ExitStatus::from_raw(c << 8);

        assert!(is_empty_clipboard_exit(code(1), b""));
        assert!(is_empty_clipboard_exit(code(1), b"   \n"));
        assert!(is_empty_clipboard_exit(code(1), b"Nothing is copied\n"));
        assert!(is_empty_clipboard_exit(code(1), b"no selection available"));
        assert!(is_empty_clipboard_exit(code(1), b"Selection is empty"));
        assert!(is_empty_clipboard_exit(
            code(1),
            b"Selection \"CLIPBOARD\" is empty"
        ));
        assert!(is_empty_clipboard_exit(code(1), b"Clipboard is empty"));
        assert!(is_empty_clipboard_exit(
            code(1),
            b"No suitable type of content copied"
        ));

        assert!(!is_empty_clipboard_exit(
            code(1),
            b"Failed to connect to a compositor"
        ));
        assert!(!is_empty_clipboard_exit(
            code(1),
            b"WAYLAND_DISPLAY not set in environment"
        ));
        assert!(!is_empty_clipboard_exit(
            code(1),
            b"compositor does not support data control"
        ));
        assert!(!is_empty_clipboard_exit(code(1), b"permission denied"));
        assert!(!is_empty_clipboard_exit(code(2), b"Nothing is copied"));
        assert!(!is_empty_clipboard_exit(code(2), b""));
        assert!(!is_empty_clipboard_exit(code(0), b""));
    }
}
