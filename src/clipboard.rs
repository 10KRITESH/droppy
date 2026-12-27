use crate::worker::Worker;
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

pub enum Action {
    Copy,
    Cut(String, std::ops::Range<usize>),
    Code(usize, std::sync::Arc<str>),
}

pub struct CopyJob {
    pub worker: Worker<bool>,
    action: Action,
}

impl CopyJob {
    pub fn start(slot: &mut Option<Self>, text: &str, action: Action) {
        if slot.is_some() {
            return;
        }
        let text = text.to_owned();
        let worker = Worker::spawn("dropy-copy", move || {
            copy_with(Command::new("wl-copy"), text.as_bytes())
        });
        if let Ok(worker) = worker {
            *slot = Some(Self { worker, action });
        }
    }

    pub fn finish(slot: &mut Option<Self>) -> Option<Action> {
        if !slot.as_ref()?.worker.is_finished() {
            return None;
        }
        let job = slot.take()?;
        if job.worker.join().unwrap_or(false) {
            Some(job.action)
        } else {
            crate::log::line("clipboard: copy failed");
            None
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

pub struct PasteJob {
    pub worker: Worker<Option<String>>,
    draft: String,
    range: std::ops::Range<usize>,
}

impl PasteJob {
    pub fn start(draft: &crate::ui::Draft) -> Option<Self> {
        let worker = Worker::spawn("dropy-paste", paste_text).ok()?;
        Some(Self {
            worker,
            draft: draft.text.clone(),
            range: draft.range(),
        })
    }

    pub fn finish(slot: &mut Option<Self>, draft: &crate::ui::Draft) -> Option<String> {
        if !slot.as_ref()?.worker.is_finished() {
            return None;
        }
        let job = slot.take()?;
        if draft.text != job.draft || draft.range() != job.range {
            return None;
        }
        let text = job.worker.join().ok()??;
        if !draft.fits(&text) {
            crate::log::line("clipboard: paste exceeds draft capacity");
            return None;
        }
        Some(text)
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

pub fn open_url(url: &str) -> bool {
    if !is_safe_url(url) {
        return false;
    }
    let child = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let Ok(mut child) = child else {
        crate::log::line("clipboard: xdg-open failed to spawn");
        return false;
    };
    std::thread::Builder::new()
        .name("dropy-url".into())
        .spawn(move || {
            let _ = child.wait();
        })
        .is_ok()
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
            assert_eq!(PasteJob::finish(&mut job, &draft), None);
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
