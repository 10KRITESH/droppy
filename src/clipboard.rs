use crate::worker::Worker;
// Clipboard & URL helpers backed by wl-copy / wl-paste / xdg-open.
// Uses explicit argv (never shell interpolation). Copy/paste enforce bounded timeouts;
// URL openers are tracked in a bounded nonblocking reaper without killing detached browsers.
use std::{
    io::Write,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const MAX_PASTE_BYTES: usize = 64 * 1024;
const PASTE_TIMEOUT: Duration = Duration::from_millis(500);
const COPY_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_OPENERS: usize = 16;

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
    pub worker: Worker<bool>,
    action: Action,
}

impl CopyJob {
    pub fn start(slot: &mut Option<Self>, text: &str, action: Action) -> Result<(), &'static str> {
        if slot.is_some() {
            return Err("Copy already in progress");
        }
        let text = text.to_owned();
        let worker = Worker::spawn("dropy-copy", move || {
            copy_with(Command::new("wl-copy"), text.as_bytes())
        })
        .map_err(|_| "Copy failed to start")?;
        *slot = Some(Self { worker, action });
        Ok(())
    }

    pub fn finish(slot: &mut Option<Self>) -> Option<CopyOutcome> {
        if !slot.as_ref()?.worker.is_finished() {
            return None;
        }
        let job = slot.take()?;
        if job.worker.join().unwrap_or(false) {
            Some(CopyOutcome::Done(job.action))
        } else {
            crate::log::line("clipboard: copy failed");
            Some(CopyOutcome::Failed)
        }
    }
}

fn copy_with(mut command: Command, mut bytes: &[u8]) -> bool {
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
        while !bytes.is_empty() && Instant::now() < deadline {
            match pipe.write(bytes) {
                Ok(0) => return Ok(false),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e.into()),
            }
        }
        drop(pipe);
        while bytes.is_empty() && Instant::now() < deadline {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            std::thread::sleep(Duration::from_millis(3));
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
    Empty,
    Failed,
}

pub struct PasteJob {
    pub worker: Worker<Option<String>>,
    draft: String,
    range: std::ops::Range<usize>,
}

impl PasteJob {
    pub fn start(draft: &crate::ui::Draft) -> Result<Self, &'static str> {
        let worker =
            Worker::spawn("dropy-paste", paste_text).map_err(|_| "Paste failed to start")?;
        Ok(Self {
            worker,
            draft: draft.text.clone(),
            range: draft.range(),
        })
    }

    pub fn finish(slot: &mut Option<Self>, draft: &crate::ui::Draft) -> Option<PasteOutcome> {
        if !slot.as_ref()?.worker.is_finished() {
            return None;
        }
        let job = slot.take()?;
        if draft.text != job.draft || draft.range() != job.range {
            return Some(PasteOutcome::Changed);
        }
        let text = match job.worker.join() {
            Ok(Some(text)) => text,
            Ok(None) => return Some(PasteOutcome::Empty),
            Err(_) => return Some(PasteOutcome::Failed),
        };
        if !draft.fits(&text) {
            crate::log::line("clipboard: paste exceeds draft capacity");
            return Some(PasteOutcome::Oversize);
        }
        Some(PasteOutcome::Text(text))
    }
}

fn paste_text() -> Option<String> {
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
            copy_with(cmd, &vec![42; 256 * 1024])
        };
        assert!(run("cat >/dev/null"));
        assert!(!run("cat >/dev/null; exit 1"));
        assert!(!run("exit 0"));
        assert!(!run("exec sleep 3"));
    }
    #[test]
    fn delayed_paste_requires_unchanged_draft() {
        let mut draft = crate::ui::Draft::default();
        let mut job = Some(PasteJob {
            worker: Worker::spawn("test", || Some("old".into())).unwrap(),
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
    }
}
