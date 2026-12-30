//! Deadline-bounded subprocess I/O without blocking on stalled pipes or
//! grandchildren that inherit stdout.
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    process::{Pid, PidfdFlags, Signal, kill_process_group, pidfd_open},
};
use std::{
    future::Future,
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        OnceLock,
        mpsc::{self, Sender},
    },
    time::{Duration, Instant},
};
#[cfg(not(test))]
use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll, Waker},
};

#[cfg(not(test))]
struct BlockingResult<T> {
    value: Option<T>,
    waker: Option<Waker>,
}

#[cfg(not(test))]
struct BlockingFuture<T>(Arc<Mutex<BlockingResult<T>>>);

#[cfg(not(test))]
impl<T> Future for BlockingFuture<T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<T> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = state.value.take() {
            Poll::Ready(value)
        } else {
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

#[cfg(not(test))]
type PoolJob = Box<dyn FnOnce() + Send + 'static>;

#[cfg(not(test))]
fn blocking_pool() -> &'static Sender<PoolJob> {
    static POOL: OnceLock<Sender<PoolJob>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PoolJob>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..2 {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("droppy-subproc-{i}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                            guard.recv()
                        };
                        match job {
                            Ok(f) => f(),
                            Err(_) => break,
                        }
                    }
                });
        }
        tx
    })
}

/// Run a blocking subprocess operation on a dedicated 2-thread worker pool
/// without occupying GPUI's shared `background_executor` threads.
/// Under `#[cfg(test)]`, executes inline so GPUI's deterministic `TestScheduler`
/// never observes wakes from an external OS thread.
#[cfg(not(test))]
pub(crate) fn spawn_blocking<T, F>(f: F) -> impl Future<Output = T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let slot = Arc::new(Mutex::new(BlockingResult {
        value: None,
        waker: None,
    }));
    let slot_tx = Arc::clone(&slot);
    let _ = blocking_pool().send(Box::new(move || {
        let res = f();
        let waker = {
            let mut state = slot_tx.lock().unwrap_or_else(|e| e.into_inner());
            state.value = Some(res);
            state.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }));
    BlockingFuture(slot)
}

#[cfg(test)]
pub(crate) fn spawn_blocking<T, F>(f: F) -> impl Future<Output = T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    std::future::ready(f())
}

const MAX_STDERR_BYTES: usize = 4096;

struct ReapGroup(Child);
impl Drop for ReapGroup {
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
                        let guard = ReapGroup(child);
                        std::thread::sleep(Duration::from_millis(40));
                        drop(guard);
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
}

fn set_nonblocking_fd<Fd: rustix::fd::AsFd>(fd: &Fd) -> Result<()> {
    let flags = fcntl_getfl(fd)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
    Ok(())
}

fn detach_child(child: Child) {
    let guard = ReapGroup(child);
    if let Some(group) = Pid::from_raw(guard.0.id() as i32) {
        let _ = kill_process_group(group, Signal::TERM);
    }
    if let Some(tx) = reaper_sender() {
        let guard = std::mem::ManuallyDrop::new(guard);
        let child = unsafe { std::ptr::read(&guard.0) };
        if let Err(err) = tx.send(child) {
            drop(ReapGroup(err.0));
        }
    } else {
        drop(guard);
    }
}

fn drain_stderr(stderr: &mut Option<ChildStderr>, buf: &mut Vec<u8>) {
    let Some(pipe) = stderr.as_mut() else {
        return;
    };
    let mut chunk = [0u8; 1024];
    for _ in 0..8 {
        match pipe.read(&mut chunk) {
            Ok(0) => {
                *stderr = None;
                break;
            }
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_STDERR_BYTES {
                    buf.drain(..buf.len() - MAX_STDERR_BYTES);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => {
                *stderr = None;
                break;
            }
        }
    }
}

fn drain_stdout(
    stdout: &mut Option<ChildStdout>,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<bool> {
    let Some(pipe) = stdout.as_mut() else {
        return Ok(false);
    };
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk) {
            Ok(0) => {
                *stdout = None;
                return Ok(false);
            }
            Ok(n) => {
                if out.len().saturating_add(n) > max_bytes {
                    bail!("Command output exceeded limit");
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(e) => return Err(e.into()),
        }
    }
}

fn write_stdin(stdin: &mut ChildStdin, data: &[u8], offset: &mut usize) -> Result<bool> {
    while *offset < data.len() {
        match stdin.write(&data[*offset..]) {
            Ok(0) => bail!("Command closed stdin unexpectedly"),
            Ok(n) => *offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// Run `cmd` with optional stdin data and optional bounded stdout capture.
///
/// `max_stdout: None` discards stdout. When `detach_after_stdin` is true and the
/// deadline expires after all stdin bytes were delivered, the still-running
/// child is detached instead of killed (used for clipboard owners that stay
/// alive to serve the selection), and `None` is returned for the status.
pub(crate) fn run_bounded(
    mut cmd: Command,
    stdin_data: Option<&[u8]>,
    max_stdout: Option<usize>,
    timeout: Duration,
    timeout_message: &'static str,
    detach_after_stdin: bool,
    owner: Option<std::sync::Weak<()>>,
) -> Result<(Option<ExitStatus>, Vec<u8>)> {
    cmd.process_group(0)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if max_stdout.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::piped());
    let cancelled = || {
        owner
            .as_ref()
            .is_some_and(|token| token.strong_count() == 0)
    };
    if cancelled() {
        bail!("Command cancelled");
    }
    let mut child = cmd.spawn().context("Failed to launch command")?;
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut err_buf = Vec::new();
    if let Some(ref pipe) = stdin
        && let Err(e) = set_nonblocking_fd(pipe)
    {
        detach_child(child);
        return Err(e);
    }
    if let Some(ref pipe) = stdout
        && let Err(e) = set_nonblocking_fd(pipe)
    {
        detach_child(child);
        return Err(e);
    }
    if let Some(ref pipe) = stderr {
        let _ = set_nonblocking_fd(pipe);
    }
    let pidfd =
        Pid::from_raw(child.id() as i32).and_then(|pid| pidfd_open(pid, PidfdFlags::empty()).ok());
    let deadline = Instant::now() + timeout;
    let max_stdout = max_stdout.unwrap_or(0);
    let data = stdin_data.unwrap_or(&[]);
    let mut offset = 0usize;
    let mut out = Vec::new();
    let mut status = None;
    if data.is_empty() {
        stdin = None;
    } else if let Some(ref mut pipe) = stdin {
        match write_stdin(pipe, data, &mut offset) {
            Ok(true) => stdin = None,
            Ok(false) => {}
            Err(e) => {
                detach_child(child);
                return Err(e);
            }
        }
    }
    let mut detached = false;
    let result: Result<()> = loop {
        drain_stderr(&mut stderr, &mut err_buf);
        if cancelled() {
            break Err(anyhow::anyhow!("Command cancelled"));
        }
        if status.is_none()
            && let Ok(Some(exit)) = child.try_wait()
        {
            status = Some(exit);
        }
        if let Some(exit) = status {
            drain_stderr(&mut stderr, &mut err_buf);
            if let Err(err) = drain_stdout(&mut stdout, &mut out, max_stdout) {
                break Err(err);
            }
            status = Some(exit);
            break Ok(());
        }
        let now = Instant::now();
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            if detach_after_stdin && stdin.is_none() {
                detached = true;
                break Ok(());
            }
            break Err(anyhow::anyhow!(timeout_message));
        }
        let ts = Timespec::try_from(if pidfd.is_none() || owner.is_some() {
            remaining.min(Duration::from_millis(10))
        } else {
            remaining
        })
        .ok();
        let (pid_ready, stdin_ready, stdout_ready) = {
            let mut fds = Vec::with_capacity(3);
            let mut pid_idx = None;
            let mut stdin_idx = None;
            let mut stdout_idx = None;
            if let Some(ref pfd) = pidfd {
                pid_idx = Some(fds.len());
                fds.push(PollFd::new(pfd, PollFlags::IN));
            }
            if let Some(ref pipe) = stdin {
                stdin_idx = Some(fds.len());
                fds.push(PollFd::new(pipe, PollFlags::OUT));
            }
            if let Some(ref pipe) = stdout {
                stdout_idx = Some(fds.len());
                fds.push(PollFd::new(pipe, PollFlags::IN));
            }
            if fds.is_empty() {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            match poll(&mut fds, ts.as_ref()) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => break Err(e.into()),
                Ok(0) => continue,
                Ok(_) => {}
            }
            (
                pid_idx.is_some_and(|i| !fds[i].revents().is_empty()),
                stdin_idx.is_some_and(|i| !fds[i].revents().is_empty()),
                stdout_idx.is_some_and(|i| !fds[i].revents().is_empty()),
            )
        };
        if pid_ready {
            match child.try_wait() {
                Ok(Some(exit)) => status = Some(exit),
                Ok(None) => {}
                Err(e) => break Err(e.into()),
            }
        }
        if stdin_ready && let Some(ref mut pipe) = stdin {
            match write_stdin(pipe, data, &mut offset) {
                Ok(true) => stdin = None,
                Ok(false) => {}
                Err(e) => break Err(e),
            }
        }
        if stdout_ready && let Err(err) = drain_stdout(&mut stdout, &mut out, max_stdout) {
            break Err(err);
        }
    };
    match result {
        Ok(()) if detached => {
            drop(stdin);
            drop(stdout);
            let _ = std::thread::Builder::new()
                .name("droppy-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
            Ok((None, Vec::new()))
        }
        Ok(()) => Ok((status, out)),
        Err(err) => {
            if status.is_none() {
                detach_child(child);
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_interrupts_running_command() {
        let owner = std::sync::Arc::new(());
        let token = std::sync::Arc::downgrade(&owner);
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(owner);
        });
        let start = Instant::now();
        let err = run_bounded(
            cmd,
            None,
            None,
            Duration::from_secs(3),
            "timeout",
            false,
            Some(token),
        )
        .unwrap_err();
        release.join().unwrap();
        assert_eq!(err.to_string(), "Command cancelled");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn times_out_stalled_stdin_writer() {
        let mut cmd = Command::new("sleep");
        cmd.arg("5");
        let payload = vec![b'x'; 1024 * 1024];
        let started = Instant::now();
        let err = run_bounded(
            cmd,
            Some(&payload),
            Some(1024),
            Duration::from_millis(120),
            "Command timed out",
            false,
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn ignores_grandchild_holding_stdout() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 3 & printf ok; exit 0");
        let started = Instant::now();
        let (status, out) = run_bounded(
            cmd,
            None,
            Some(1024),
            Duration::from_secs(2),
            "Command timed out",
            false,
            None,
        )
        .unwrap();
        assert_eq!(out, b"ok");
        assert!(status.unwrap().success());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn writes_stdin_and_reads_stdout() {
        let cmd = Command::new("cat");
        let (status, out) = run_bounded(
            cmd,
            Some(b"hello stdin"),
            Some(1024),
            Duration::from_secs(2),
            "Command timed out",
            false,
            None,
        )
        .unwrap();
        assert_eq!(out, b"hello stdin");
        assert!(status.unwrap().success());
    }

    #[test]
    fn timeout_kills_grandchild_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            &format!("sleep 30 & echo $! > '{}' && wait", pid_file.display()),
        ]);
        let err = run_bounded(
            cmd,
            None,
            None,
            Duration::from_millis(150),
            "Command timed out",
            false,
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        std::thread::sleep(Duration::from_millis(120));
        if let Ok(text) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse::<i32>()
            && let Some(p) = Pid::from_raw(pid)
        {
            assert!(
                rustix::process::test_kill_process(p).is_err(),
                "grandchild {pid} still alive after timeout"
            );
        }
    }
}
