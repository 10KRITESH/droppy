//! A dedicated socket closes on worker exit, including panic. poll sees EOF
//! until the result is consumed, so completion cannot race the next sleep.
use std::{io, os::unix::net::UnixStream, thread};

pub struct Worker<T> {
    pub ready: UnixStream,
    thread: thread::JoinHandle<T>,
}
impl<T: Send + 'static> Worker<T> {
    pub fn spawn(name: &str, run: impl FnOnce() -> T + Send + 'static) -> io::Result<Self> {
        let (ready, signal) = UnixStream::pair()?;
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            let _signal = signal;
            run()
        })?;
        Ok(Self { ready, thread })
    }
    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }
    pub fn join(self) -> thread::Result<T> {
        self.thread.join()
    }
}
