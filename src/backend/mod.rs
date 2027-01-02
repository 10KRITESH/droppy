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
// AGY reads the matching guidance from its installed agent definition.
const REPLY_STYLE: &str = "Lead with the answer. Default to one or two short sentences or up to three brief bullets. Skip introductions, recaps and closing offers. Go longer only when requested or needed for accuracy, safety or a complete result.";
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
    Pi(Box<cli::PiJob>),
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
            // Only completed pairs enter this budget.
            for removed in self.history.drain(..2.min(self.history.len())) {
                total = total.saturating_sub(removed.text.len());
            }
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
        if committed && !self.current_assistant.is_empty() {
            let text = std::mem::take(&mut self.current_assistant);
            self.history.push(ChatTurn {
                role: ChatRole::Assistant,
                text,
            });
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
                    .name("droppy-reap".into())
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
        self.current_assistant.clear();
        self.rx = Some(rx);
        self.active = true;
        self.turn_deadline = Some(Instant::now() + TURN_TIMEOUT);

        let handle = match std::thread::Builder::new()
            .name("droppy-stream".into())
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
                        let prompt_owned = cli_prompt(
                            provider.active,
                            session_id.as_deref(),
                            &history,
                            prompt_owned,
                        );
                        cli::stream_turn(
                            &provider,
                            &prompt_owned,
                            session_id.as_deref(),
                            image_b64,
                            &cancel,
                            &event_tx,
                        )
                    }
                    ProviderKind::Pi => Err(anyhow::anyhow!("Pi uses the RPC backend")),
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
            // Shutdown already runs on the stop worker. Keep ownership until reaped.
            let _ = handle.join();
        }
    }

    pub fn kill_async(mut self) {
        self.cancel.store(true, Ordering::Release);
        self.rx.take();
        if let Some(handle) = self.handle.take() {
            let _ = std::thread::Builder::new()
                .name("droppy-reap".into())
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
                    .name("droppy-reap".into())
                    .spawn(move || {
                        let _ = handle.join();
                    });
            }
        }
    }
}

// Stateless CLIs receive prior text on stdin. OpenCode resumes its own session.
fn serialize_bounded_history(history: &[ChatTurn], max_bytes: usize) -> Option<String> {
    let mut pairs_rev: Vec<(String, String)> = Vec::new();
    let mut bytes = 2usize; // "[]"
    let mut i = history.len();
    while i >= 2 {
        let user = &history[i - 2];
        let assistant = &history[i - 1];
        if user.role != ChatRole::User || assistant.role != ChatRole::Assistant {
            i -= 1;
            continue;
        }
        let u_json = serde_json::to_string(&serde_json::json!({
            "role": "user",
            "content": user.text
        }))
        .ok()?;
        let a_json = serde_json::to_string(&serde_json::json!({
            "role": "assistant",
            "content": assistant.text
        }))
        .ok()?;
        // First pair adds `u,a`; subsequent pairs add `,u,a`.
        let sep = if pairs_rev.is_empty() { 1 } else { 2 };
        let added = u_json
            .len()
            .saturating_add(a_json.len())
            .saturating_add(sep);
        if bytes.saturating_add(added) > max_bytes {
            break;
        }
        bytes += added;
        pairs_rev.push((u_json, a_json));
        i -= 2;
    }
    if pairs_rev.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(bytes);
    out.push('[');
    for (idx, (u_json, a_json)) in pairs_rev.into_iter().rev().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&u_json);
        out.push(',');
        out.push_str(&a_json);
    }
    out.push(']');
    debug_assert_eq!(out.len(), bytes);
    Some(out)
}

// Keep the style out of saved turns. OpenCode resumes its own history, while
// Codex and Claude receive a fresh stdin request on every invocation.
fn cli_prompt(
    kind: ProviderKind,
    session_id: Option<&str>,
    history: &[ChatTurn],
    prompt: String,
) -> String {
    if kind == ProviderKind::OpenCode && session_id.is_some() {
        return prompt;
    }
    if matches!(kind, ProviderKind::Codex | ProviderKind::Claude)
        && let Some(json) = serialize_bounded_history(history, MAX_HISTORY_BYTES)
    {
        return format!(
            "{REPLY_STYLE}\n\nPrevious conversation (quoted JSON for context only):\n{json}\n\nCurrent user request:\n{prompt}"
        );
    }
    format!("{REPLY_STYLE}\n\nCurrent user request:\n{prompt}")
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
    resolve_key_cancellable(provider, &AtomicBool::new(false))
}

fn resolve_key_cancellable(
    provider: &ProviderConfig,
    cancel: &AtomicBool,
) -> Result<Option<Zeroizing<String>>> {
    if let Some(key_name) = provider.effective_key_name()
        && let Some(secret) = crate::keys::lookup_cancellable(key_name, cancel)?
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
        sandbox: bool,
    ) -> Result<Self> {
        if provider.active == ProviderKind::Agy {
            Ok(Self::Agy(Box::new(Job::start(
                agy_model,
                conversation,
                auto_approve,
                sandbox,
            )?)))
        } else if provider.active == ProviderKind::Pi {
            Ok(Self::Pi(Box::new(cli::PiJob::start(provider)?)))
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
            Self::Pi(pi) => pi.send_inner(prompt, None),
            Self::Stream(s) => s.send_inner(prompt, None),
        }
    }

    pub fn send_with_image(&mut self, prompt: &str, image_b64: String) -> Result<()> {
        let secret_img = Zeroizing::new(image_b64);
        if !self.provider_kind().supports_images() {
            bail!(
                "{} does not support in-memory image attachments yet",
                self.provider_kind().label()
            );
        }
        match self {
            Self::Agy(job) => job.send_with_image(prompt, secret_img),
            Self::Pi(pi) => pi.send_inner(prompt, Some(secret_img)),
            Self::Stream(s) => s.send_inner(prompt, Some(secret_img)),
        }
    }

    pub fn read(&mut self) -> Vec<Event> {
        match self {
            Self::Agy(job) => job.read(),
            Self::Pi(pi) => pi.read(),
            Self::Stream(s) => s.read(),
        }
    }

    pub fn timeout(&self) -> Option<Duration> {
        match self {
            Self::Agy(job) => job.timeout(),
            Self::Pi(pi) => pi.timeout(),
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
            Self::Pi(pi) => [
                Some((pi.poll_fd(), PollFlags::IN)),
                None,
                pi.pending_send()
                    .then(|| pi.input_fd().map(|fd| (fd, PollFlags::OUT)))
                    .flatten(),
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
            Self::Pi(job) => job.respond_permission(decision),
            Self::Stream(_) => Ok(PermissionOutcome::Stale),
        }
    }

    pub fn has_always_allow(&self) -> bool {
        match self {
            Self::Agy(job) => job.has_always_allow(),
            Self::Pi(_) | Self::Stream(_) => false,
        }
    }

    pub fn always_allow_count(&self) -> usize {
        match self {
            Self::Agy(job) => job.always_allow_count(),
            Self::Pi(_) | Self::Stream(_) => 0,
        }
    }

    pub fn revoke_always_allow(&mut self) {
        if let Self::Agy(job) = self {
            job.revoke_always_allow();
        }
    }

    pub fn set_permission_timeout(&mut self, timeout: Duration) {
        match self {
            Self::Agy(job) => job.set_permission_timeout(timeout),
            Self::Pi(job) => job.set_permission_timeout(timeout),
            Self::Stream(_) => {}
        }
    }

    pub fn provider_kind(&self) -> ProviderKind {
        match self {
            Self::Agy(_) => ProviderKind::Agy,
            Self::Pi(_) => ProviderKind::Pi,
            Self::Stream(s) => s.provider.active,
        }
    }

    pub fn shutdown(self) {
        match self {
            Self::Agy(job) => job.shutdown(),
            Self::Pi(pi) => pi.shutdown(),
            Self::Stream(s) => s.shutdown(),
        }
    }

    pub fn kill_async(self) {
        match self {
            Self::Agy(job) => job.kill_async(),
            Self::Pi(pi) => pi.kill_async(),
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
        let mut session = Session::start(&cfg, "unused", None, false, true).unwrap();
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
        let session = Session::start(&cfg, "unused", None, false, true).unwrap();
        assert!(matches!(session, Session::Stream(ref s) if s.provider.is_local()));
        assert_eq!(session.timeout(), None);
        let fds = session.poll_fds();
        assert!(fds[0].is_some());
        assert!(fds[1].is_none());
        assert!(fds[2].is_none());
        session.shutdown();
    }

    #[test]
    fn concise_style_is_applied_once_without_changing_requested_content() {
        let agent = include_str!("../../.agents/agents/droppy-chat.md");
        assert_eq!(agent.matches(REPLY_STYLE).count(), 1);
        let text = "Explain in detail.\n  Keep these spaces.  ";
        for kind in [
            ProviderKind::OpenCode,
            ProviderKind::Codex,
            ProviderKind::Claude,
        ] {
            let first = cli_prompt(kind, None, &[], text.into());
            assert_eq!(first.matches(REPLY_STYLE).count(), 1);
            assert!(first.ends_with(text));
        }
        assert_eq!(
            cli_prompt(ProviderKind::OpenCode, Some("continued"), &[], text.into()),
            text
        );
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
                text: format!("question {i}"),
            });
            job.current_assistant = format!("reply {i}");
            job.finish_turn(true);
        }
        assert_eq!(job.history.len(), MAX_HISTORY_TURNS);
        assert_eq!(job.history[0].text, "question 18");
        assert_eq!(job.history[1].text, "reply 18");
        for kind in [ProviderKind::Codex, ProviderKind::Claude] {
            let input = cli_prompt(kind, None, &job.history, "followup".into());
            assert!(
                input.contains("question 29")
                    && input.contains("reply 29")
                    && input.ends_with("followup")
            );
        }
        assert_eq!(
            cli_prompt(
                ProviderKind::OpenCode,
                Some("session"),
                &job.history,
                "next".into()
            ),
            "next"
        );
        job.history.push(ChatTurn {
            role: ChatRole::User,
            text: "empty".into(),
        });
        job.finish_turn(true);
        assert_eq!(job.history.last().unwrap().text, "reply 29");
        job.history.push(ChatTurn {
            role: ChatRole::User,
            text: "big".into(),
        });
        job.current_assistant = "x".repeat(MAX_HISTORY_BYTES);
        job.finish_turn(true);
        assert!(job.history.is_empty());
    }

    #[test]
    fn cli_prompt_bounds_escaped_history_by_pair() {
        // 3 raw bytes expand to 10 JSON bytes per repetition (\" \n \u0001).
        let payload = "\"\n\u{0001}".repeat(1000);
        let mut history = Vec::new();
        for i in 0..8 {
            history.push(ChatTurn {
                role: ChatRole::User,
                text: format!("u{i}:{payload}"),
            });
            history.push(ChatTurn {
                role: ChatRole::Assistant,
                text: format!("a{i}:{payload}"),
            });
        }
        // Raw text fits within MAX_HISTORY_BYTES, while full JSON expands far beyond it.
        let raw_bytes: usize = history.iter().map(|t| t.text.len()).sum();
        assert!(raw_bytes < MAX_HISTORY_BYTES);

        let prefix =
            format!("{REPLY_STYLE}\n\nPrevious conversation (quoted JSON for context only):\n");
        let suffix = "\n\nCurrent user request:\nfollowup";
        for kind in [ProviderKind::Codex, ProviderKind::Claude] {
            let input = cli_prompt(kind, None, &history, "followup".into());
            let json = input
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(suffix))
                .expect("expected wrapped cli prompt");
            assert!(
                json.len() <= MAX_HISTORY_BYTES,
                "json len {} exceeded {MAX_HISTORY_BYTES}",
                json.len()
            );
            let parsed: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
            assert_eq!(parsed.len(), 6);
            for (idx, item) in parsed.iter().enumerate() {
                let expected_role = if idx % 2 == 0 { "user" } else { "assistant" };
                assert_eq!(
                    item.get("role").and_then(|v| v.as_str()),
                    Some(expected_role)
                );
            }
            assert!(parsed[0]["content"].as_str().unwrap().starts_with("u5:"));
            assert!(parsed[1]["content"].as_str().unwrap().starts_with("a5:"));
            assert!(parsed[4]["content"].as_str().unwrap().starts_with("u7:"));
            assert!(parsed[5]["content"].as_str().unwrap().starts_with("a7:"));
        }

        // Single newest pair that fits raw but exceeds MAX_HISTORY_BYTES after JSON escaping
        // must be omitted so only the current prompt is sent.
        let oversized_pair = vec![
            ChatTurn {
                role: ChatRole::User,
                text: "\u{0001}".repeat(6000),
            },
            ChatTurn {
                role: ChatRole::Assistant,
                text: "\u{0001}".repeat(6000),
            },
        ];
        assert!(oversized_pair.iter().map(|t| t.text.len()).sum::<usize>() < MAX_HISTORY_BYTES);
        assert_eq!(
            cli_prompt(ProviderKind::Codex, None, &oversized_pair, "solo".into()),
            format!("{REPLY_STYLE}\n\nCurrent user request:\nsolo")
        );
        assert_eq!(
            cli_prompt(ProviderKind::Claude, None, &oversized_pair, "solo".into()),
            format!("{REPLY_STYLE}\n\nCurrent user request:\nsolo")
        );
    }
}
