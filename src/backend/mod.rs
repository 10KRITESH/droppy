pub mod cli;
pub mod http;

use crate::{
    agy::{Event, Job, PermissionDecision, PermissionOutcome},
    config::{ProviderConfig, ProviderKind},
};
use anyhow::{Result, bail};
use rustix::event::PollFlags;
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(crate) const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_HISTORY_TURNS: usize = 24;
const MAX_HISTORY_BYTES: usize = 64 * 1024;
const MAX_ASSISTANT_BYTES: usize = 64 * 1024;
const EVENT_CHANNEL_CAP: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRole {
    User,
    Assistant,
}

#[derive(Clone, Debug)]
pub struct ChatTurn {
    pub role: ChatRole,
    pub text: String,
}

/// Sender handed to background streaming threads; wakes the Wayland `poll()` fd on every push.
pub(crate) struct EventTx {
    tx: SyncSender<Event>,
    wakeup: UnixStream,
    cancel: Arc<AtomicBool>,
}

impl EventTx {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub(crate) fn send(&self, event: Event) -> bool {
        let mut pending = event;
        loop {
            match self.tx.try_send(pending) {
                Ok(()) => {
                    let _ = (&self.wakeup).write(&[1]);
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(ev)) => {
                    if self.is_cancelled() {
                        return false;
                    }
                    pending = ev;
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
}

pub enum Session {
    Agy(Box<Job>),
    Stream(Box<StreamJob>),
}

pub struct StreamJob {
    provider: ProviderConfig,
    wakeup: UnixStream,
    wakeup_tx: UnixStream,
    rx: Option<Receiver<Event>>,
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    active: bool,
    turn_deadline: Option<Instant>,
    history: Vec<ChatTurn>,
    current_assistant: String,
    session_id: Option<String>,
}

impl StreamJob {
    pub fn start(provider: &ProviderConfig, conversation: Option<&str>) -> Result<Self> {
        provider.valid().map_err(|e| anyhow::anyhow!(e))?;
        let (wakeup, wakeup_tx) = UnixStream::pair()?;
        wakeup.set_nonblocking(true)?;
        wakeup_tx.set_nonblocking(true)?;
        let session_id = conversation
            .filter(|id| cli::is_valid_session_id(id))
            .map(str::to_owned);
        Ok(Self {
            provider: provider.clone(),
            wakeup,
            wakeup_tx,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            handle: None,
            active: false,
            turn_deadline: None,
            history: Vec::new(),
            current_assistant: String::new(),
            session_id,
        })
    }

    fn trim_history(&mut self) {
        let mut total: usize = self.history.iter().map(|t| t.text.len()).sum();
        while self.history.len() > MAX_HISTORY_TURNS || total > MAX_HISTORY_BYTES {
            let removed = self.history.remove(0);
            total = total.saturating_sub(removed.text.len());
        }
    }

    fn drain_wakeup(&mut self) {
        let mut buf = [0u8; 64];
        loop {
            match self.wakeup.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    fn finish_turn(&mut self, committed: bool) {
        self.active = false;
        self.turn_deadline = None;
        if committed {
            let text = std::mem::take(&mut self.current_assistant);
            if !text.is_empty() {
                self.history.push(ChatTurn {
                    role: ChatRole::Assistant,
                    text,
                });
            }
            self.trim_history();
        } else {
            self.current_assistant.clear();
            if self
                .history
                .last()
                .is_some_and(|t| t.role == ChatRole::User)
            {
                self.history.pop();
            }
        }
        if let Some(handle) = self.handle.take() {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                // Keep thread handle dropped only after marking finished; it will exit shortly.
                let _ = std::thread::Builder::new()
                    .name("dropy-reap".into())
                    .spawn(move || {
                        let _ = handle.join();
                    });
            }
        }
    }

    fn send_inner(&mut self, prompt: &str, image_b64: Option<Zeroizing<String>>) -> Result<()> {
        if self.active {
            if self.handle.as_ref().is_some_and(JoinHandle::is_finished) {
                self.finish_turn(false);
            } else {
                bail!("A turn is already in progress");
            }
        }
        if image_b64.is_some() && !self.provider.active.supports_images() {
            bail!(
                "{} does not support in-memory image attachments yet",
                self.provider.active.label()
            );
        }
        self.drain_wakeup();
        self.cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(EVENT_CHANNEL_CAP);
        let event_tx = EventTx {
            tx,
            wakeup: self.wakeup_tx.try_clone()?,
            cancel: Arc::clone(&self.cancel),
        };
        let provider = self.provider.clone();
        let prompt_owned = prompt.to_owned();
        let history = self.history.clone();
        let session_id = self.session_id.clone();
        let cancel = Arc::clone(&self.cancel);

        self.history.push(ChatTurn {
            role: ChatRole::User,
            text: prompt_owned.clone(),
        });
        self.trim_history();
        self.current_assistant.clear();
        self.rx = Some(rx);
        self.active = true;
        self.turn_deadline = Some(Instant::now() + TURN_TIMEOUT);

        let handle = match std::thread::Builder::new()
            .name("dropy-stream".into())
            .spawn(move || {
                let res = match provider.active {
                    ProviderKind::Ollama | ProviderKind::OpenAiCompat | ProviderKind::Anthropic => {
                        http::stream_turn(
                            &provider,
                            &history,
                            &prompt_owned,
                            image_b64,
                            &cancel,
                            &event_tx,
                        )
                    }
                    ProviderKind::OpenCode | ProviderKind::Codex | ProviderKind::Claude => {
                        cli::stream_turn(
                            &provider,
                            &prompt_owned,
                            session_id.as_deref(),
                            &cancel,
                            &event_tx,
                        )
                    }
                    ProviderKind::Agy => Err(anyhow::anyhow!("AGY uses the ACP backend")),
                };
                if let Err(err) = res {
                    if cancel.load(Ordering::Relaxed) {
                        event_tx.send(Event::Cancelled);
                    } else {
                        event_tx.send(Event::Failed(format!("{err:#}")));
                    }
                }
            }) {
            Ok(h) => h,
            Err(e) => {
                self.history.pop();
                self.rx = None;
                self.active = false;
                self.turn_deadline = None;
                return Err(e.into());
            }
        };
        self.handle = Some(handle);
        Ok(())
    }

    pub fn read(&mut self) -> Vec<Event> {
        self.drain_wakeup();
        let mut events = Vec::new();
        let mut terminal: Option<bool> = None;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        match &ev {
                            Event::Conversation(id) if cli::is_valid_session_id(id) => {
                                self.session_id = Some(id.clone());
                            }
                            Event::Delta(delta) => {
                                if self.current_assistant.len() < MAX_ASSISTANT_BYTES {
                                    let avail = MAX_ASSISTANT_BYTES - self.current_assistant.len();
                                    let take = floor_char_boundary(delta, avail);
                                    self.current_assistant.push_str(&delta[..take]);
                                }
                            }
                            Event::Done => terminal = Some(true),
                            Event::Cancelled | Event::Failed(_) | Event::End(_) => {
                                terminal = Some(false);
                            }
                            _ => {}
                        }
                        events.push(ev);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        if self.active && terminal.is_none() {
                            terminal = Some(false);
                            events.push(Event::End("Provider stream closed unexpectedly.".into()));
                        }
                        break;
                    }
                }
            }
        }
        if let Some(committed) = terminal {
            self.finish_turn(committed);
        } else if self.active && self.turn_deadline.is_some_and(|d| Instant::now() >= d) {
            self.cancel.store(true, Ordering::Release);
            self.finish_turn(false);
            events.push(Event::End("Provider request timed out.".into()));
        }
        events
    }

    pub fn timeout(&self) -> Option<Duration> {
        if !self.active {
            return None;
        }
        self.turn_deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    pub fn shutdown(mut self) {
        self.cancel.store(true, Ordering::Release);
        self.rx.take();
        if let Some(handle) = self.handle.take() {
            let until = Instant::now() + Duration::from_millis(350);
            while !handle.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                let _ = std::thread::Builder::new()
                    .name("dropy-reap".into())
                    .spawn(move || {
                        let _ = handle.join();
                    });
            }
        }
    }

    pub fn kill_async(mut self) {
        self.cancel.store(true, Ordering::Release);
        self.rx.take();
        if let Some(handle) = self.handle.take() {
            let _ = std::thread::Builder::new()
                .name("dropy-reap".into())
                .spawn(move || {
                    let _ = handle.join();
                });
        }
    }
}

impl Drop for StreamJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.rx.take();
        if let Some(handle) = self.handle.take() {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                let _ = std::thread::Builder::new()
                    .name("dropy-reap".into())
                    .spawn(move || {
                        let _ = handle.join();
                    });
            }
        }
    }
}

fn floor_char_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    let mut i = max;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Resolve an API key from the OS keyring first, then optionally from the single
/// standard environment variable for this provider when `env_fallback` is true.
pub fn resolve_api_key(provider: &ProviderConfig) -> Result<Option<Zeroizing<String>>> {
    if let Some(key_name) = provider.effective_key_name()
        && let Some(secret) = crate::keys::lookup(key_name)?
    {
        return Ok(Some(secret));
    }
    if provider.env_fallback
        && let Some(var) = provider.active.env_var_name()
        && let Some(val) = std::env::var_os(var)
        && let Ok(s) = val.into_string()
        && !s.is_empty()
    {
        return Ok(Some(Zeroizing::new(s)));
    }
    Ok(None)
}

impl Session {
    pub fn start(
        provider: &ProviderConfig,
        agy_model: &str,
        conversation: Option<&str>,
        auto_approve: bool,
    ) -> Result<Self> {
        if provider.active == ProviderKind::Agy {
            Ok(Self::Agy(Box::new(Job::start(
                agy_model,
                conversation,
                auto_approve,
            )?)))
        } else {
            Ok(Self::Stream(Box::new(StreamJob::start(
                provider,
                conversation,
            )?)))
        }
    }

    pub fn send(&mut self, prompt: &str) -> Result<()> {
        match self {
            Self::Agy(job) => job.send(prompt),
            Self::Stream(s) => s.send_inner(prompt, None),
        }
    }

    pub fn send_with_image(&mut self, prompt: &str, image_b64: String) -> Result<()> {
        if !self.provider_kind().supports_images() {
            bail!(
                "{} does not support in-memory image attachments yet",
                self.provider_kind().label()
            );
        }
        match self {
            Self::Agy(job) => job.send_with_image(prompt, image_b64),
            Self::Stream(s) => s.send_inner(prompt, Some(Zeroizing::new(image_b64))),
        }
    }

    pub fn read(&mut self) -> Vec<Event> {
        match self {
            Self::Agy(job) => job.read(),
            Self::Stream(s) => s.read(),
        }
    }

    pub fn timeout(&self) -> Option<Duration> {
        match self {
            Self::Agy(job) => job.timeout(),
            Self::Stream(s) => s.timeout(),
        }
    }

    pub fn poll_fds(&self) -> [Option<(BorrowedFd<'_>, PollFlags)>; 3] {
        match self {
            Self::Agy(job) => [
                Some((job.output.as_fd(), PollFlags::IN)),
                job.err.as_ref().map(|e| (e.as_fd(), PollFlags::IN)),
                job.pending().then_some((job.input.as_fd(), PollFlags::OUT)),
            ],
            Self::Stream(s) => [Some((s.wakeup.as_fd(), PollFlags::IN)), None, None],
        }
    }

    pub fn respond_permission(
        &mut self,
        decision: PermissionDecision,
    ) -> Result<PermissionOutcome> {
        match self {
            Self::Agy(job) => job.respond_permission(decision),
            Self::Stream(_) => Ok(PermissionOutcome::Stale),
        }
    }

    pub fn has_always_allow(&self) -> bool {
        match self {
            Self::Agy(job) => job.has_always_allow(),
            Self::Stream(_) => false,
        }
    }

    pub fn always_allow_count(&self) -> usize {
        match self {
            Self::Agy(job) => job.always_allow_count(),
            Self::Stream(_) => 0,
        }
    }

    pub fn revoke_always_allow(&mut self) {
        if let Self::Agy(job) = self {
            job.revoke_always_allow();
        }
    }

    pub fn set_permission_timeout(&mut self, timeout: Duration) {
        if let Self::Agy(job) = self {
            job.set_permission_timeout(timeout);
        }
    }

    pub fn provider_kind(&self) -> ProviderKind {
        match self {
            Self::Agy(_) => ProviderKind::Agy,
            Self::Stream(s) => s.provider.active,
        }
    }

    pub fn shutdown(self) {
        match self {
            Self::Agy(job) => job.shutdown(),
            Self::Stream(s) => s.shutdown(),
        }
    }

    pub fn kill_async(self) {
        match self {
            Self::Agy(job) => job.kill_async(),
            Self::Stream(s) => s.kill_async(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_image_on_cli_stream_providers() {
        let cfg = ProviderConfig {
            active: ProviderKind::OpenCode,
            ..Default::default()
        };
        let mut session = Session::start(&cfg, "unused", None, false).unwrap();
        let err = session
            .send_with_image("describe", "AAAA".into())
            .unwrap_err()
            .to_string();
        assert!(err.contains("OpenCode"));
        assert!(err.contains("does not support in-memory image attachments yet"));
        assert!(!session.provider_kind().supports_approvals());
        assert!(session.provider_kind().supports_tools());
        assert_eq!(
            session
                .respond_permission(PermissionDecision::Allow)
                .unwrap(),
            PermissionOutcome::Stale
        );
        session.shutdown();
    }

    #[test]
    fn stream_poll_fd_exposes_wakeup_socket() {
        let cfg = ProviderConfig {
            active: ProviderKind::Ollama,
            ..Default::default()
        };
        let session = Session::start(&cfg, "unused", None, false).unwrap();
        assert!(matches!(session, Session::Stream(ref s) if s.provider.is_local()));
        assert_eq!(session.timeout(), None);
        let fds = session.poll_fds();
        assert!(fds[0].is_some());
        assert!(fds[1].is_none());
        assert!(fds[2].is_none());
        session.shutdown();
    }

    #[test]
    fn history_trimming_enforces_limits() {
        let cfg = ProviderConfig {
            active: ProviderKind::Ollama,
            ..Default::default()
        };
        let mut job = StreamJob::start(&cfg, None).unwrap();
        for i in 0..30 {
            job.history.push(ChatTurn {
                role: ChatRole::User,
                text: format!("msg {i}"),
            });
            job.trim_history();
        }
        assert!(job.history.len() <= MAX_HISTORY_TURNS);
        job.history.push(ChatTurn {
            role: ChatRole::Assistant,
            text: "x".repeat(MAX_HISTORY_BYTES + 10),
        });
        job.trim_history();
        let bytes: usize = job.history.iter().map(|t| t.text.len()).sum();
        assert!(bytes <= MAX_HISTORY_BYTES);
    }
}
