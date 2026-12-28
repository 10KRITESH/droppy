use crate::worker::Worker;
// Clipboard & URL helpers backed by wl-copy / wl-paste / xdg-open.
// Uses explicit argv (never shell interpolation). Copy/paste enforce bounded timeouts;
// URL openers are tracked in a bounded nonblocking reaper without killing detached browsers.
use std::{
    io::Write,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_PASTE_BYTES: usize = 64 * 1024;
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
    Cut(String, std::ops::Range<usize>),
    Code(usize, std::sync::Arc<str>),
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
        let worker = Worker::spawn("dropy-copy", move || {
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
    let mut pipe = child.stdin.take().unwrap();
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
        let worker = Worker::spawn("dropy-paste", move || paste_text(&worker_cancel))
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

fn classify_collect_error(err: &anyhow::Error) -> PasteOutcome {
    if err
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return PasteOutcome::HelperMissing;
    }
    let msg = err.to_string();
    if msg.contains("timed out") || msg.contains("exit before deadline") {
        PasteOutcome::Timeout
    } else if msg.contains("exceeded limit") {
        PasteOutcome::TooLarge
    } else {
        PasteOutcome::Failed
    }
}

fn paste_with(cmd: Command, cancel: &AtomicBool) -> PasteOutcome {
    let (data, status) =
        match crate::agy::collect_stdout(cmd, MAX_PASTE_BYTES, PASTE_TIMEOUT, Some(cancel)) {
            Ok(res) => res,
            Err(err) => {
                if cancel.load(Ordering::Relaxed) {
                    return PasteOutcome::Changed;
                }
                return classify_collect_error(&err);
            }
        };
    if cancel.load(Ordering::Relaxed) {
        return PasteOutcome::Changed;
    }
    if !status.success() {
        crate::log::line(&format!("clipboard: wl-paste exited with {status}"));
        return PasteOutcome::Failed;
    }
    let raw = String::from_utf8_lossy(&data);
    let cleaned: String = raw
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect();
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

pub fn is_safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.len() <= 2048
        && !url.chars().any(|c| {
            c.is_control()
                || c.is_ascii_whitespace()
                || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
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
        let child = Command::new("xdg-open")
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
        assert!(!is_safe_url("file:///etc/passwd"));
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("https://example.com/\nfoo"));
        assert!(!is_safe_url("https://example.com/with space"));
        assert!(!is_safe_url("https://example.com/\tfoo"));
        assert!(!is_safe_url("https://example.com/\u{202E}gpj.exe"));
        assert!(!is_safe_url("https://example.com/\u{2066}foo\u{2069}"));
    }
    #[test]
    fn paste_distinguishes_error_outcomes() {
        let cancel = AtomicBool::new(false);
        let missing = Command::new("/nonexistent/dropy-wl-paste-binary");
        assert_eq!(paste_with(missing, &cancel), PasteOutcome::HelperMissing);

        let mut slow = Command::new("sh");
        slow.args(["-c", "exec sleep 2"]);
        assert_eq!(paste_with(slow, &cancel), PasteOutcome::Timeout);

        let mut huge = Command::new("sh");
        huge.args(["-c", "head -c 70000 /dev/zero"]);
        assert_eq!(paste_with(huge, &cancel), PasteOutcome::TooLarge);

        let mut fail = Command::new("sh");
        fail.args(["-c", "exit 1"]);
        assert_eq!(paste_with(fail, &cancel), PasteOutcome::Failed);

        let mut empty = Command::new("sh");
        empty.args(["-c", "printf ''"]);
        assert_eq!(paste_with(empty, &cancel), PasteOutcome::Empty);

        let mut ok = Command::new("sh");
        ok.args(["-c", "printf 'hello'"]);
        assert_eq!(paste_with(ok, &cancel), PasteOutcome::Text("hello".into()));
    }
}
