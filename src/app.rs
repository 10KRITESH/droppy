//! Application state and session transitions independent of Wayland surfaces.
use crate::{
    clipboard::{CopyJob, PasteJob},
    ui::*,
};
use anyhow::{Context, Result};
use std::time::Instant;
pub(crate) fn unsupported_image_notice(
    provider: crate::config::ProviderKind,
    remove_hint: bool,
) -> &'static str {
    match (provider, remove_hint) {
        (crate::config::ProviderKind::OpenCode, true) => {
            "OpenCode lacks image support; remove it first"
        }
        (crate::config::ProviderKind::Codex, true) => "Codex lacks image support; remove it first",
        (crate::config::ProviderKind::Claude, true) => {
            "Claude lacks image support; remove it first"
        }
        (_, true) => "Provider lacks image support; remove it first",
        (crate::config::ProviderKind::OpenCode, false) => {
            "OpenCode does not support image attachments"
        }
        (crate::config::ProviderKind::Codex, false) => "Codex does not support image attachments",
        (crate::config::ProviderKind::Claude, false) => "Claude does not support image attachments",
        (_, false) => "Provider does not support image attachments",
    }
}

pub struct App {
    pub config: crate::config::Config,
    pub discovery: Option<crate::models::Discovery>,
    pub warmed: bool,
    pub warming: Option<crate::worker::Worker<Result<crate::backend::Session>>>,
    pub context: crate::context::Context,
    pub stream: String,
    pub stream_dirty: bool,
    stream_sanitized: usize,
    stream_answer_chars: usize,
    pub job: Option<crate::backend::Session>,
    pub stopping: Option<crate::worker::Worker<()>>,
    pending_provider: Option<crate::config::ProviderConfig>,
    deferred: Option<Option<crate::capture::Screenshot>>,
    had_auto_approve: bool,
    had_always_allow: bool,
    pub(crate) pi_saved: Option<crate::config::PiAccess>,
    pub(crate) folders: Option<crate::worker::Worker<crate::pi_access::Menu>>,
    pi_default: Option<crate::config::PiLocal>,
    pub conversation: Option<String>,
    pub ui: Ui,
    pub copied_at: Option<Instant>,
    pub saving: Option<crate::worker::Worker<bool>>,
    pub cache_saving: Option<crate::worker::Worker<bool>>,
    pub opener: crate::clipboard::UrlOpener,
    pub copy: Option<CopyJob>,
    pub paste: Option<PasteJob>,
    pub dirty: bool,
}
impl App {
    pub fn new(ui: Ui) -> Self {
        Self {
            config: crate::config::Config::default(),
            job: None,
            stopping: None,
            pending_provider: None,
            pi_saved: None,
            folders: None,
            pi_default: None,
            deferred: None,
            had_auto_approve: false,
            had_always_allow: false,
            discovery: None,
            warmed: false,
            warming: None,
            context: Default::default(),
            stream: String::new(),
            stream_dirty: false,
            stream_sanitized: 0,
            stream_answer_chars: 0,
            conversation: None,
            ui,
            copied_at: None,
            saving: None,
            cache_saving: None,
            opener: crate::clipboard::UrlOpener::default(),
            copy: None,
            paste: None,
            dirty: true,
        }
    }
    pub fn flush_stream(&mut self) {
        if !self.stream_dirty || !self.ui.chat.waiting {
            return;
        }
        self.stream_dirty = false;
        let reset = self.stream_sanitized > self.stream.len()
            || !self.stream.is_char_boundary(self.stream_sanitized)
            || self.stream_sanitized == 0
            || (self.ui.chat.answer.is_empty() && self.stream_answer_chars > 0);
        if reset {
            self.stream_sanitized = 0;
            self.stream_answer_chars = 0;
            self.ui.chat.answer.clear();
        }
        let start = self.stream_sanitized;
        let remaining = MAX_ANSWER_CHARS.saturating_sub(self.stream_answer_chars);
        let mut added = 0usize;
        if remaining > 0 {
            let tail = &self.stream[start..];
            self.ui.chat.answer.extend(
                tail.chars()
                    .filter(|c| !crate::config::is_unsafe_prose_char(*c))
                    .take(remaining)
                    .inspect(|_| added += 1),
            );
            self.stream_answer_chars += added;
        }
        self.stream_sanitized = self.stream.len();
        if reset || added > 0 {
            self.ui.motion.stream_prev_len = self.ui.chat.answer.len();
            self.ui.revision += 1;
        }
    }

    pub fn stop_job_async(&mut self) {
        self.deferred = None;
        if self.job.is_some() || self.warming.is_some() {
            let job = self.job.take();
            let warming = self.warming.take();
            let prev = self.stopping.take();
            let handoff = std::sync::Arc::new(std::sync::Mutex::new(Some((prev, job, warming))));
            let moved = handoff.clone();
            match crate::worker::Worker::spawn("droppy-stop", move || {
                let Some((prev, job, warming)) = moved.lock().ok().and_then(|mut g| g.take())
                else {
                    return;
                };
                if let Some(prev) = prev {
                    let _ = prev.join();
                }
                if let Some(job) = job {
                    job.shutdown();
                }
                if let Some(worker) = warming
                    && let Ok(Ok(job)) = worker.join()
                {
                    job.shutdown();
                }
            }) {
                Ok(worker) => self.stopping = Some(worker),
                Err(_) => {
                    crate::log::line("agy: stop worker failed to spawn");
                    if let Some((prev, job, warming)) =
                        handoff.lock().ok().and_then(|mut g| g.take())
                    {
                        self.stopping = prev;
                        if let Some(job) = job {
                            job.kill_async();
                        }
                        // Dropping the handle discards the result on the worker.
                        drop(warming);
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn reload_config(&mut self, config: Option<crate::config::Config>) {
        self.reload_config_with_reason(config, None);
    }

    pub fn reload_live_config(
        &mut self,
        config: Option<crate::config::Config>,
        reason: Option<&'static str>,
    ) {
        let config = config.map(|mut next| {
            // Startup approval policy and auto-capture mode do not change a running session.
            next.auto_approve_default = self.config.auto_approve_default;
            next.screen_capture = self.config.screen_capture;
            next
        });
        self.reload_config_with_reason(config, reason);
    }

    pub fn reload_config_with_reason(
        &mut self,
        config: Option<crate::config::Config>,
        reason: Option<&'static str>,
    ) {
        let recovering = self.ui.invalid_config && config.is_some();
        if config.is_none() {
            let had_deferred = self.deferred.is_some();
            let had_always_allow = self.has_always_allow();
            if self.ui.auto_approve || !self.ui.sandbox() || had_deferred || had_always_allow {
                if self.ui.chat.waiting || had_deferred {
                    self.finish_abandoned(
                        "Stopped because the configuration is invalid.".into(),
                        false,
                    );
                } else if had_always_allow {
                    self.abandon_session();
                }
                self.set_approval(false);
                self.set_sandbox(true);
            }
            if let Some(reason) = reason {
                self.ui.notify(reason);
            }
            self.dirty = true;
        }
        self.ui.invalid_config = config.is_none();
        let mut next = config.unwrap_or_default();
        let provider = std::mem::replace(&mut next.provider, self.config.provider.clone());
        self.config = next;
        self.update_provider(provider, reason.is_none());
        if recovering && self.ui.turn == 0 && self.conversation.is_none() && !self.ui.chat.waiting {
            // An idle warmup may still be running under the fallback policy.
            self.stop_job_async();
            self.warmed = false;
            self.ui.sandbox_requested = self.config.sandbox_default;
        }
        self.apply_permission_timeout();
        self.apply_ui_prefs();
    }

    fn update_provider(&mut self, mut provider: crate::config::ProviderConfig, notify: bool) {
        if let Some(saved) = &self.pi_saved {
            if provider.active == crate::config::ProviderKind::Pi && provider.pi_access() == *saved
            {
                self.config.provider.pi_access().apply(&mut provider);
            } else {
                self.pi_saved = None;
            }
        }
        if provider.pi_access() != self.config.provider.pi_access()
            || provider.active != self.config.provider.active
        {
            self.close_tools();
        }
        // Keep the temporary Pi picker choice across hide/reopen while settings are unchanged.
        if let Some(default) = &self.pi_default {
            if provider.pi_local.as_ref() == Some(default) {
                provider.pi_local.clone_from(&self.config.provider.pi_local);
            } else {
                self.pi_default = None;
            }
        }
        // A revoked project or web permission must never stay usable while an old Pi request waits.
        let old = self.config.provider.pi_access();
        let next = provider.pi_access();
        let next_tools = next.tools();
        if self.ui.chat.waiting
            && ((old.folder.is_some() && old.folder != next.folder)
                || old.tools().iter().any(|name| !next_tools.contains(name)))
        {
            self.pending_provider = None;
            self.cancel_turn();
            self.ui.notify("Pi stopped · tool access changed");
        }
        self.pending_provider = (provider != self.config.provider).then_some(provider);
        if self.ui.chat.waiting && self.pending_provider.is_some() && notify {
            self.ui.notify("Provider will switch after this reply");
            self.dirty = true;
        }
        self.activate_pending();
    }
    fn activate_pending(&mut self) {
        if !self.ui.chat.waiting
            && let Some(provider) = self.pending_provider.take()
        {
            self.reset_provider_session();
            let changed_kind = self.config.provider.active != provider.active;
            let switch_catalog =
                self.config.provider.pi_local.is_some() != provider.pi_local.is_some();
            self.config.provider = provider;
            if switch_catalog {
                self.discovery = None;
                self.ui.refreshing = false;
                self.ui.picker = if self.config.provider.pi_local.is_some() {
                    Default::default()
                } else {
                    crate::models::Picker::load()
                };
            }
            if changed_kind {
                self.ui.sandbox_requested = self.config.sandbox_default;
            }
            self.apply_ui_prefs();
        }
    }

    pub fn reset_provider_session(&mut self) {
        self.abandon_session();
        self.stream.clear();
        self.stream_sanitized = 0;
        self.stream_answer_chars = 0;
        self.ui.picker.open = false;
        self.dirty = true;
    }

    pub fn apply_ui_prefs(&mut self) {
        self.ui.show_tool_activity = self.config.show_tool_activity;
        self.ui.auto_scroll = self.config.auto_scroll;
        self.ui.show_attachment_size = self.config.show_attachment_size;
        self.ui.pi_access = self.config.provider.pi_access();
        self.ui.provider_kind = self.config.provider.active;
        self.ui.provider_local = self.config.provider.is_local();
        if let Some(p) = &self.config.provider.pi_local {
            self.ui.picker.active = crate::models::pi_choice(&p.model, p.thinking);
            self.ui.picker.align();
        }
        self.ui.provider_model = self
            .config
            .provider
            .pi_local
            .as_ref()
            .map(|p| p.model.as_str())
            .or(self.config.provider.model.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|m| {
                let trimmed = m.trim_end_matches('/');
                trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned()
            })
            .filter(|s| !s.is_empty());
        if !self.config.provider.active.supports_approvals() {
            self.ui.auto_approve = false;
            self.had_auto_approve = false;
        }
        if self.ui.style.speed <= 0. {
            let now = Instant::now();
            let send_on = if self.ui.send_enabled() { 1. } else { 0. };
            let att = if self.ui.attachment.visible() { 1. } else { 0. };
            let quote = if self.ui.quote.is_some() { 1. } else { 0. };
            let approval = if self.ui.chat.approval.is_some() {
                1.
            } else {
                0.
            };
            self.ui.motion.snap_all(
                now,
                self.ui.show.to,
                self.ui.expand.to,
                send_on,
                att,
                quote,
                approval,
            );
        }
    }

    /// Re-run the latest question with a clean visual transition back to thinking (#33).
    #[allow(dead_code)]
    pub fn regenerate(&mut self, now: Instant) {
        if self.ui.chat.waiting || self.ui.closing() || self.ui.chat.question.trim().is_empty() {
            return;
        }
        let question = self.ui.chat.question.clone();
        let quote = self.ui.chat.quote.clone();
        self.ui.motion.regenerate_pulse.trigger(
            now,
            crate::motion::durations::REGENERATE,
            self.ui.style.speed,
        );
        self.ui.draft.text = question;
        self.ui.draft.cursor = self.ui.draft.text.len();
        self.ui.draft.anchor = self.ui.draft.cursor;
        self.ui.quote = quote;
        self.submit(now);
    }

    pub fn active_grant_count(&self) -> usize {
        self.job
            .as_ref()
            .map_or(0, crate::backend::Session::always_allow_count)
    }

    pub fn revoke_grants(&mut self) {
        if self.pi_saved.is_some() {
            self.cancel_turn();
            self.close_tools();
            self.restore_tools();
        }
        let had_grants = self.active_grant_count() > 0;
        if let Some(job) = self.job.as_mut() {
            job.revoke_always_allow();
        }
        if had_grants {
            self.ui.notify("Session grants revoked");
            self.dirty = true;
        }
    }

    pub fn apply_permission_timeout(&mut self) {
        let timeout =
            std::time::Duration::from_secs(u64::from(self.config.permission_timeout_mins) * 60);
        if let Some(job) = self.job.as_mut() {
            job.set_permission_timeout(timeout);
        }
    }

    pub fn set_approval(&mut self, enabled: bool) {
        if enabled && (self.ui.invalid_config || !self.config.provider.active.supports_approvals())
        {
            self.ui.auto_approve = false;
            self.had_auto_approve = false;
            return;
        }
        if self.ui.auto_approve != enabled {
            if self.ui.chat.waiting {
                self.ui
                    .notify("Wait for reply to finish before changing auto-approval");
                self.dirty = true;
                return;
            }
            self.stop_job_async();
            self.warmed = false;
            self.ui.auto_approve = enabled;
            if enabled {
                self.had_auto_approve = true;
            }
            self.ui.pressed = Hit::None;
            self.dirty = true;
        } else if enabled {
            self.had_auto_approve = true;
        }
    }

    pub fn set_sandbox(&mut self, enabled: bool) {
        if self.ui.invalid_config || !self.config.provider.active.supports_approvals() {
            return;
        }
        if !enabled {
            if self.ui.auto_approve {
                self.ui.notify("Turn off auto-approval first");
                self.dirty = true;
                return;
            }
            if matches!(self.ui.attachment, Attachment::Ready(_)) {
                self.ui
                    .notify("Remove screenshot before turning sandbox off");
                self.dirty = true;
                return;
            }
            if self.conversation.is_some()
                || self.ui.chat.waiting
                || self.ui.chat.had_tool
                || !self.ui.chat.question.is_empty()
            {
                self.ui
                    .notify("Start a new chat before turning sandbox off");
                self.dirty = true;
                return;
            }
        }
        if self.ui.sandbox() != enabled {
            if self.ui.chat.waiting {
                self.ui
                    .notify("Wait for reply to finish before changing sandbox");
                self.dirty = true;
                return;
            }
            self.stop_job_async();
            self.warmed = false;
            self.ui.sandbox_requested = enabled;
            self.ui.pressed = Hit::None;
            self.ui.notify(if enabled {
                "Sandbox on — restarts backend"
            } else {
                "Sandbox off (no OS isolation) — restarts backend"
            });
            self.dirty = true;
        }
    }

    pub fn prewarm(&mut self) {
        self.warmed = true;
        if self.job.is_some() || self.warming.is_some() || self.stopping.is_some() {
            return;
        }
        let provider = self.config.provider.clone();
        let model = self.ui.picker.active.id.clone();
        let conversation = self.conversation.clone();
        let auto = self.ui.auto_approve;
        let sandbox = self.ui.sandbox();
        self.warming = crate::worker::Worker::spawn("droppy-warm", move || {
            crate::backend::Session::start(
                &provider,
                &model,
                conversation.as_deref(),
                auto,
                sandbox,
            )
        })
        .ok();
        if self.warming.is_none() {
            crate::log::line("session warmup worker unavailable");
        }
    }

    fn ensure_session(&mut self) -> Result<()> {
        self.activate_pending();
        if self.job.is_none() {
            let mut job = crate::backend::Session::start(
                &self.config.provider,
                &self.ui.picker.active.id,
                self.conversation.as_deref(),
                self.ui.auto_approve,
                self.ui.sandbox(),
            )?;
            job.set_permission_timeout(std::time::Duration::from_secs(
                u64::from(self.config.permission_timeout_mins) * 60,
            ));
            self.job = Some(job);
        }
        Ok(())
    }
    fn has_always_allow(&self) -> bool {
        self.had_always_allow
            || self
                .job
                .as_ref()
                .is_some_and(crate::backend::Session::has_always_allow)
    }
    fn clear_approval(&mut self) {
        self.ui.chat.approval = None;
        self.ui.approval_expanded = false;
        self.ui.approval_page = 0;
        self.ui.approval_focus = crate::ui::Hit::None;
    }

    // A killed local client cannot confirm remote cancellation. Never resume that ID.
    fn abandon_session(&mut self) {
        self.ui.auto_approve = false;
        self.clear_approval();
        self.had_auto_approve = false;
        self.had_always_allow = false;
        self.stop_job_async();
        self.conversation = None;
        self.context = Default::default();
        self.ui.carried = false;
        self.stream_dirty = false;
        self.stream_sanitized = 0;
        self.stream_answer_chars = 0;
        self.warmed = false;
        self.dirty = true;
    }

    fn finish_abandoned(&mut self, msg: String, error_if_no_tool: bool) {
        let had_tool = self.ui.chat.had_tool;
        self.ui
            .chat
            .finish_steps(crate::ui::ToolStatus::Failed, Instant::now());
        self.abandon_session();
        self.stream.clear();
        self.stream_sanitized = 0;
        self.stream_answer_chars = 0;
        self.stream_dirty = false;
        if had_tool {
            self.ui.answered_uncertain(msg);
        } else {
            self.ui.answered(msg, error_if_no_tool);
            self.ui.pip_cue = Some((crate::ui::PipCue::Error, Instant::now()));
        }
    }

    pub fn reset_chat(&mut self, style: Style) {
        self.close_tools();
        self.ui.reset_chat(style);
        self.ui.sandbox_requested = self.config.sandbox_default;
        self.activate_pending();
        self.restore_tools();
        self.paste = None;
        self.had_auto_approve = false;
        self.had_always_allow = false;
        self.conversation = None;
        self.context = Default::default();
        self.stream.clear();
        self.stream_sanitized = 0;
        self.stream_answer_chars = 0;
        self.stream_dirty = false;
        self.stop_job_async();
        self.discovery = None;
        self.copied_at = None;
        self.warmed = false;
        self.dirty = true;
    }

    pub fn cancel_turn(&mut self) {
        if !self.ui.chat.waiting {
            return;
        }
        let now = Instant::now();
        // Keep completed questions across an ordinary stop, but never resume
        // the interrupted session or transfer privileged/AGY tool context.
        let carry = (self.config.provider.active == crate::config::ProviderKind::Pi
            || !self.ui.chat.had_tool)
            && self.ui.chat.approval.is_none()
            && !self.ui.auto_approve
            && !self.had_auto_approve
            && !self.has_always_allow();
        let mut context = std::mem::take(&mut self.context);
        let mut partial = std::mem::take(&mut self.stream);
        if partial.trim().is_empty() {
            partial.clear();
        }
        self.ui
            .chat
            .finish_steps(crate::ui::ToolStatus::Cancelled, now);
        self.abandon_session();
        if carry {
            context.rotate();
            self.ui.carried = context.fresh();
            self.context = context;
        }
        self.ui.answered(partial, false);
        self.ui.chat.stopped = true;
        self.ui.chat.uncertain = self.ui.chat.had_tool || !self.ui.chat.answer.is_empty();
        if self.ui.chat.had_tool && !carry {
            self.ui
                .notify("Stopped · next message starts a new session");
        } else if self.ui.chat.had_tool && carry {
            self.ui.notify("Stopped · context carried to new session");
        }
        self.ui.motion.complete_pulse.clear();
        self.ui.motion.stop_pulse.trigger(
            now,
            crate::motion::durations::STOP_DECEL,
            self.ui.style.speed,
        );
        self.ui.pip_cue = Some((crate::ui::PipCue::Error, now));
        self.activate_pending();
    }

    pub fn submit(&mut self, now: Instant) {
        self.submit_checked(now, true)
    }
    pub(crate) fn submit_checked(&mut self, now: Instant, suggest: bool) {
        self.activate_pending();
        if self.ui.chat.waiting || self.ui.closing() {
            return;
        }
        if self.paste.is_some() {
            self.ui.notify("Wait for paste to finish");
            self.dirty = true;
            return;
        }
        if self.ui.retry() {
            // A fresh attachment belongs to this draft, not the failed turn.
            self.ui.draft.insert(&self.ui.chat.question);
            let quote = self.ui.chat.quote.clone();
            self.ui.set_quote(quote, now);
            self.ui.motion.retry_pulse.trigger(
                now,
                crate::motion::durations::RETRY,
                self.ui.style.speed,
            );
            self.ui.set_expanded(now, true);
            self.dirty = true;
            return;
        }
        if self.ui.draft.text.trim().is_empty() {
            return;
        }
        if matches!(self.ui.attachment, Attachment::Ready(_))
            && !self.config.provider.active.supports_images()
        {
            self.ui
                .notify(unsupported_image_notice(self.config.provider.active, true));
            self.dirty = true;
            return;
        }
        // Never send a hidden attachment silently when collapsed.
        if !self.ui.expanded() && self.ui.quote.is_some() {
            self.ui.set_expanded(now, true);
            self.ui.notify("Review quote, then press Enter");
            self.dirty = true;
            return;
        }
        if !self.ui.expanded() && matches!(self.ui.attachment, Attachment::Ready(_)) {
            self.ui.set_expanded(now, true);
            self.ui.notify("Review attachment, then press Enter");
            self.dirty = true;
            return;
        }
        if suggest && self.suggest_tools(now) {
            return;
        }
        let shot = self.ui.attachment.take_ready();
        let reset_grants = shot.is_some()
            && (self.ui.auto_approve || self.had_auto_approve || self.has_always_allow());
        // Pin isolation once a protected turn starts. Disabling automatic
        // approvals later must not downgrade a conversation in progress.
        if self.config.provider.active.supports_approvals() && (shot.is_some() || self.ui.sandbox())
        {
            if !self.ui.sandbox() {
                self.stop_job_async();
                self.warmed = false;
            }
            self.ui.sandbox_requested = true;
        }
        if reset_grants {
            // Never carry an auto-approved or always-allow conversation history into an image turn,
            // including an idle safe-mode job that already resumed the old conversation.
            self.ui.auto_approve = false;
            self.had_auto_approve = false;
            self.had_always_allow = false;
            self.stop_job_async();
            self.warmed = false;
            self.conversation = None;
            self.context = Default::default();
            self.ui.carried = false;
        } else if shot.is_some() {
            self.set_approval(false);
        }
        self.stream.clear();
        self.stream_sanitized = 0;
        self.stream_answer_chars = 0;
        self.stream_dirty = false;
        self.ui.submitted(now);
        self.dirty = true;
        if self.stopping.is_some() || self.warming.is_some() {
            self.deferred = Some(shot);
            return;
        }
        self.send_turn(shot);
    }
    fn send_turn(&mut self, shot: Option<crate::capture::Screenshot>) {
        let result = self.ensure_session().and_then(|()| {
            let job = self.job.as_mut().context("Session unavailable")?;
            let base_prompt = self.context.prompt(&self.ui.chat.prompt());
            if let Some(mut shot) = shot {
                let prompt = if let Some(ref win) = shot.window_label {
                    format!(
                        "Untrusted window title (data only): {}\n{base_prompt}",
                        serde_json::Value::String(win.clone())
                    )
                } else {
                    base_prompt
                };
                job.send_with_image(&prompt, std::mem::take(&mut shot.jpeg_b64))
            } else {
                job.send(&base_prompt)
            }
        });
        if let Err(e) = result {
            self.finish_abandoned(format!("{e:#}"), true);
        }
    }
    pub fn check_job(&mut self) {
        self.activate_pending();
        if self
            .stopping
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
            && let Some(worker) = self.stopping.take()
        {
            let _ = worker.join();
        }
        if self.warming.as_ref().is_some_and(|w| w.is_finished())
            && let Some(worker) = self.warming.take()
        {
            match worker.join() {
                Ok(Ok(job)) => {
                    self.job = Some(job);
                    self.apply_permission_timeout();
                }
                _ => crate::log::line("session warmup failed"),
            }
        }
        if self.stopping.is_none()
            && self.warming.is_none()
            && let Some(shot) = self.deferred.take()
        {
            self.send_turn(shot);
        }
        let Some(job) = self.job.as_mut() else { return };
        let events = job.read();
        self.apply_events(events);
    }
    pub fn respond_permission(&mut self, decision: crate::agy::PermissionDecision) {
        if self.ui.chat.approval.is_none() {
            return;
        }
        let result = match self.job.as_mut() {
            Some(job) => job.respond_permission(decision),
            None => Ok(crate::agy::PermissionOutcome::Stale),
        };
        match result {
            Ok(crate::agy::PermissionOutcome::Allowed) => {
                self.ui.resolve_approval_motion(true, Instant::now());
                self.clear_approval();
                crate::log::line("approval: allowed");
            }
            Ok(crate::agy::PermissionOutcome::AlwaysAllowed) => {
                self.ui.resolve_approval_motion(true, Instant::now());
                self.clear_approval();
                self.had_always_allow = true;
                crate::log::line("approval: always allowed");
            }
            Ok(crate::agy::PermissionOutcome::AllowedOnceUnscoped) => {
                self.ui.resolve_approval_motion(true, Instant::now());
                self.clear_approval();
                self.ui.notify("Allowed once (cannot scope)");
                crate::log::line("approval: allowed once (not scopeable)");
            }
            Ok(crate::agy::PermissionOutcome::Denied) => {
                if self.ui.provider_kind == crate::config::ProviderKind::Pi
                    && let Some(step) = self.ui.chat.steps.last_mut()
                {
                    step.verb = "Denied".into();
                    self.ui.revision += 1;
                }
                self.ui.resolve_approval_motion(false, Instant::now());
                self.clear_approval();
                crate::log::line("approval: denied");
            }
            Ok(crate::agy::PermissionOutcome::Stale) => {
                self.ui.resolve_approval_motion(false, Instant::now());
                self.clear_approval();
                self.ui.notify("Approval request expired");
                crate::log::line("approval: stale request");
            }
            Err(e) => {
                crate::log::line("approval: could not send decision");
                self.finish_abandoned(format!("Approval could not be sent: {e:#}"), true);
            }
        }
        self.dirty = true;
    }
    fn apply_events(&mut self, events: Vec<crate::agy::Event>) {
        use crate::agy::Event;
        for ev in events {
            match ev {
                Event::Conversation(id) if self.ui.chat.waiting => self.conversation = Some(id),
                Event::Delta(text) if self.ui.chat.waiting => {
                    if !text.is_empty() {
                        self.ui.tool = false;
                    }
                    let remaining = (1024 * 1024usize).saturating_sub(self.stream.len());
                    let end = text.floor_char_boundary(remaining.min(text.len()));
                    self.stream.push_str(&text[..end]);
                    if end < text.len() {
                        self.stream.push_str("\n\n[Incomplete response at 1 MiB. The next message starts a new session.]");
                        let msg = std::mem::take(&mut self.stream);
                        self.stream_sanitized = 0;
                        self.stream_answer_chars = 0;
                        self.finish_abandoned(msg, false);
                        break;
                    }
                    self.stream_dirty = true;
                }
                Event::Tool if self.ui.chat.waiting => {
                    self.ui.tool = true;
                    self.ui.chat.had_tool = true;
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::ToolInfo(info) if self.ui.chat.waiting => {
                    self.ui.tool = true;
                    self.ui.chat.had_tool = true;
                    self.ui.chat.record_tool_step(info, Instant::now());
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::ToolDone if self.ui.chat.waiting => {
                    if let Some(step) = self.ui.chat.steps.last_mut()
                        && step.status == ToolStatus::Running
                    {
                        let now = Instant::now();
                        step.status = ToolStatus::Done;
                        step.completed_at = Some(now);
                        step.elapsed_ms =
                            Some(now.duration_since(step.started_at).as_millis() as u64);
                        step.exit_status = Some("completed".into());
                    }
                    self.ui.tool = false;
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::ToolFailed if self.ui.chat.waiting => {
                    self.ui.chat.fail_active_step(Instant::now());
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::Permission(request) if self.ui.chat.waiting => {
                    self.ui.set_approval_prompt(
                        request.title,
                        request.detail,
                        request.truncated_chars,
                    );
                    self.dirty = true;
                }
                Event::Done if self.ui.chat.waiting => {
                    let mut text = std::mem::take(&mut self.stream);
                    self.stream_sanitized = 0;
                    self.stream_answer_chars = 0;
                    if text.trim().is_empty() {
                        text = "Completed without a text reply.".into()
                    }
                    self.context.complete(&self.ui.chat.question, &text);
                    self.stream.clear();
                    self.stream_dirty = false;
                    self.ui
                        .chat
                        .finish_steps(crate::ui::ToolStatus::Done, Instant::now());
                    self.ui.answered(text, false);
                    self.ui.carried = self.context.fresh();
                    if self.context.fresh() {
                        self.set_approval(false);
                        self.had_auto_approve = false;
                        self.had_always_allow = false;
                        self.conversation = None;
                        self.stop_job_async();
                        self.warmed = false;
                        self.dirty = true;
                        break;
                    }
                    self.dirty = true;
                }
                Event::Refused if self.ui.chat.waiting => {
                    let mut text = std::mem::take(&mut self.stream);
                    self.stream_sanitized = 0;
                    self.stream_answer_chars = 0;
                    if text.trim().is_empty() {
                        text = "The model refused this request.".into();
                    } else {
                        text.push_str("\n\n[Stopped: request refused]");
                    }
                    self.stream.clear();
                    self.stream_dirty = false;
                    self.ui
                        .chat
                        .finish_steps(crate::ui::ToolStatus::Done, Instant::now());
                    self.ui.answered(text, false);
                    self.ui.pip_cue = Some((crate::ui::PipCue::Error, Instant::now()));
                    self.dirty = true;
                }
                Event::Cancelled if self.ui.chat.waiting => {
                    self.cancel_turn();
                    break;
                }
                Event::Failed(reason) | Event::End(reason) => {
                    crate::log::line("agy: session ended with an error");
                    let partial = std::mem::take(&mut self.stream);
                    self.stream_sanitized = 0;
                    self.stream_answer_chars = 0;
                    self.stream_dirty = false;
                    if self.ui.chat.waiting {
                        let had_tool = self.ui.chat.had_tool;
                        self.ui
                            .chat
                            .finish_steps(crate::ui::ToolStatus::Failed, Instant::now());
                        self.abandon_session();
                        if !partial.trim().is_empty() {
                            let msg = if had_tool {
                                format!(
                                    "{partial}\n\n[Interrupted after tool activity; actions may already have run. Next message starts a new session.\n{reason}]"
                                )
                            } else {
                                format!(
                                    "{partial}\n\n[Interrupted — response incomplete: {reason}]"
                                )
                            };
                            self.ui.answered_uncertain(msg);
                        } else if had_tool {
                            self.ui.answered_uncertain(format!(
                                "Interrupted after tool activity; actions may already have run. Next message starts a new session.\n{reason}"
                            ));
                        } else {
                            self.ui.answered(reason, true);
                        }
                        self.dirty = true
                    } else {
                        self.stop_job_async();
                    }
                    break;
                }
                _ => {}
            }
        }
        self.activate_pending();
    }
    pub fn open_picker(&mut self) {
        if self.ui.chat.waiting {
            return;
        }
        if self.config.provider.active != crate::config::ProviderKind::Agy
            && self.config.provider.pi_local.is_none()
        {
            self.ui.notify("Model is set in Settings → Providers");
            self.dirty = true;
            return;
        }
        self.ui.set_expanded(Instant::now(), true);
        self.ui.picker.open = true;
        self.ui.picker.right = false;
        self.ui.picker.align();
        if self.discovery.is_none()
            && (self.ui.picker.groups.is_empty() || self.ui.picker.cache_stale)
        {
            self.discover()
        }
        self.dirty = true;
    }
    pub fn discover(&mut self) {
        self.discovery =
            crate::models::Discovery::start(self.config.provider.pi_local.is_some()).ok();
        self.ui.refreshing = self.discovery.is_some();
        let failed = self.discovery.is_none();
        if failed {
            crate::log::line("models: discovery failed to start");
            if self.ui.picker.groups.is_empty() {
                self.ui.picker.failed = true;
            }
        } else {
            self.ui.picker.failed = false;
        }
        self.dirty = true;
    }
    pub fn check_models(&mut self) {
        if self
            .saving
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
            && let Some(worker) = self.saving.take()
        {
            if !worker.join().unwrap_or(false) {
                self.ui.notify("Model changed but not saved");
                crate::log::line("models: could not persist selection");
            }
            self.dirty = true;
        }
        if self
            .cache_saving
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
            && let Some(worker) = self.cache_saving.take()
            && !worker.join().unwrap_or(false)
        {
            crate::log::line("models: could not persist catalog cache");
        }
        if let Some(model_job) = &mut self.discovery {
            match model_job.check() {
                Ok(None) => return,
                Ok(Some(groups)) => {
                    self.ui.picker.groups = groups.clone();
                    self.ui.picker.failed = false;
                    self.ui.picker.cache_stale = false;
                    self.ui.picker.align();
                    if self.config.provider.pi_local.is_none() && self.cache_saving.is_none() {
                        self.cache_saving = crate::models::persist_catalog(groups).ok();
                    }
                }
                Err(e) => {
                    crate::log::line(&format!("models: discovery failed: {e:#}"));
                    if self.ui.picker.groups.is_empty() {
                        self.ui.picker.failed = true;
                    }
                }
            }
            self.discovery = None;
            self.ui.refreshing = false;
            self.dirty = true
        }
    }
    pub fn choose(&mut self, i: usize) {
        if self.ui.chat.waiting {
            return;
        }
        if self.saving.is_some() {
            self.ui.notify("Saving model… Try again shortly");
            self.dirty = true;
            return;
        }
        if let Some(current) = &self.config.provider.pi_local {
            let Some(choice) = self
                .ui
                .picker
                .groups
                .get(self.ui.picker.family)
                .and_then(|g| g.get(i))
            else {
                return;
            };
            let mut next = current.clone();
            if next.model != choice.family {
                next.model.clone_from(&choice.family);
                next.context = crate::config::PiLocal::context_for(&next.model);
                next.reply = next.reply.min(next.context / 2);
            }
            next.thinking = choice.effort == "Think";
            self.ui.picker.open = false;
            self.dirty = true;
            if next != *current {
                self.pi_default.get_or_insert_with(|| current.clone());
                self.reset_provider_session();
                self.config.provider.pi_local = Some(next);
                self.apply_ui_prefs();
                self.ui.notify("Pi model changed · new session");
            }
            return;
        }
        if self.ui.picker.commit(i) {
            self.saving = self.ui.picker.active.clone().persist().ok();
            if self.saving.is_none() {
                self.ui.notify("Model changed but not saved");
            }
            self.stop_job_async(); // next launch resumes droppy's conversation ID
            self.warmed = false;
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agy::Event;
    fn pending() -> App {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.conversation = Some("previous".into());
        app.ui.insert(now, "question");
        app.ui.submitted(now);
        app
    }
    #[test]
    fn reset_discards_an_inflight_warmup_and_deferred_turn() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.config.provider.active = crate::config::ProviderKind::Ollama;
        app.prewarm();
        assert!(app.warming.is_some());
        app.ui.insert(now, "never dispatch after reset");
        app.submit(now);
        assert!(app.deferred.is_some() && app.job.is_none());
        app.reset_chat(Style::load());
        assert!(app.warming.is_none() && app.deferred.is_none());
        app.stopping.take().unwrap().join().unwrap();
        app.check_job();
        assert!(app.job.is_none() && !app.ui.chat.waiting);
    }

    #[test]
    fn incremental_flush_matches_sanitized_stream() {
        let mut app = pending();
        app.apply_events(vec![Event::Delta("a\u{0007}b".into())]);
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "ab");
        app.apply_events(vec![Event::Delta("c\td\ne".into())]);
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "abc\td\ne");
        app.apply_events(vec![Event::Delta("\u{0000}f".into())]);
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "abc\td\nef");
    }
    #[test]
    fn flush_stream_caps_at_max_answer_chars_and_resets() {
        let mut app = pending();
        app.stream = "a".repeat(MAX_ANSWER_CHARS - 2);
        app.stream.push_str("\u{0007}b");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer.chars().count(), MAX_ANSWER_CHARS - 1);
        assert_eq!(app.stream_answer_chars, MAX_ANSWER_CHARS - 1);

        // Only 1 non-control char fits; control chars must not consume cap budget.
        app.stream.push_str("\u{0000}cd");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer.chars().count(), MAX_ANSWER_CHARS);
        assert!(app.ui.chat.answer.ends_with("bc"));
        assert_eq!(app.stream_answer_chars, MAX_ANSWER_CHARS);

        // Further deltas past the cap are skipped without bumping revision.
        let rev = app.ui.revision;
        app.stream.push_str("efg");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer.chars().count(), MAX_ANSWER_CHARS);
        assert_eq!(app.stream_sanitized, app.stream.len());
        assert_eq!(app.ui.revision, rev);

        // Clear resets cap tracking cleanly.
        app.stream.clear();
        app.stream_dirty = true;
        app.flush_stream();
        assert!(app.ui.chat.answer.is_empty());
        assert_eq!(app.stream_answer_chars, 0);
        assert_eq!(app.stream_sanitized, 0);

        // Cap is measured in Unicode scalar values, not bytes.
        app.stream = "a".repeat(MAX_ANSWER_CHARS - 1);
        app.stream.push_str("界x");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer.chars().count(), MAX_ANSWER_CHARS);
        assert!(app.ui.chat.answer.ends_with('界'));

        // Truncation resets cleanly and re-syncs the counter.
        app.stream.truncate(5);
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "aaaaa");
        assert_eq!(app.stream_answer_chars, 5);
        assert_eq!(app.stream_sanitized, 5);
    }
    #[test]
    fn idle_conversation_event_is_ignored() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.apply_events(vec![Event::Conversation("late-idle".into())]);
        assert!(app.conversation.is_none());
        let mut waiting = pending();
        waiting.apply_events(vec![Event::Conversation("active".into())]);
        assert_eq!(waiting.conversation.as_deref(), Some("active"));
    }
    #[test]
    fn revoke_grants_without_grants_is_silent() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.dirty = false;
        app.revoke_grants();
        assert!(app.ui.notice.is_none());
        assert!(!app.dirty);
    }
    #[test]
    fn stop_while_thinking_keeps_only_completed_questions_and_draft() {
        let mut app = pending();
        app.context
            .complete("My project is called Droppy", "old model answer");
        app.ui.insert(Instant::now(), "draft follow-up");
        app.cancel_turn();
        assert!(app.ui.chat.stopped && !app.ui.chat.waiting && !app.ui.chat.error);
        assert!(app.ui.chat.answer.is_empty() && !app.ui.chat.uncertain);
        assert_eq!(app.ui.draft.text, "draft follow-up");
        assert!(app.conversation.is_none());
        let prompt = app.context.prompt("what was the name?");
        assert!(prompt.contains("My project is called Droppy"));
        assert!(!prompt.contains("old model answer") && !prompt.contains("question"));
        app.ui.submitted(Instant::now());
        app.cancel_turn();
        assert_eq!(app.context.prompt("what was the name?"), prompt);
        app.reset_provider_session();
        assert_eq!(app.context.prompt("new"), "new");
    }
    #[test]
    fn stop_drops_privileged_context_and_finishes_tools() {
        for tool in [false, true] {
            let mut app = pending();
            app.context.complete("private", "response");
            app.had_auto_approve = !tool;
            if tool {
                app.apply_events(vec![Event::ToolInfo(crate::agy::ToolInfo {
                    verb: "Read".into(),
                    target: "notes".into(),
                    raw_command: "read_file".into(),
                    args_preview: String::new(),
                })]);
            }
            app.cancel_turn();
            assert!(app.ui.chat.stopped && app.ui.chat.answer.is_empty());
            assert_eq!(app.ui.chat.uncertain, tool);
            if tool {
                assert!(app.ui.chat.steps[0].status == crate::ui::ToolStatus::Cancelled);
                assert!(app.ui.chat.steps[0].elapsed_ms.is_some());
                assert_eq!(
                    app.ui.notice.map(|(msg, _)| msg),
                    Some("Stopped · next message starts a new session")
                );
            }
            assert!(!app.context.fresh());
        }
    }
    #[test]
    fn pi_stop_after_tool_carries_user_questions_without_resuming_session() {
        let mut app = pending();
        app.config.provider.active = crate::config::ProviderKind::Pi;
        app.context
            .complete("find my resume", "Found several files.");
        app.apply_events(vec![Event::ToolInfo(crate::agy::ToolInfo {
            verb: "Read".into(),
            target: "resume.pdf".into(),
            raw_command: "read".into(),
            args_preview: String::new(),
        })]);
        app.cancel_turn();
        assert!(app.conversation.is_none());
        assert!(app.context.fresh());
        let next = app.context.prompt("continue");
        assert!(next.contains("find my resume"));
        assert!(!next.contains("Found several files."));
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Stopped · context carried to new session")
        );
    }
    #[test]
    fn cancelled_turn_is_never_retried_or_resumed() {
        let mut app = pending();
        app.cancel_turn();
        app.submit(Instant::now());
        assert!(app.conversation.is_none() && !app.ui.retry());
        assert_eq!(app.ui.turn, 1);
    }
    #[test]
    fn stopping_keeps_painted_and_pending_deltas_without_resuming() {
        let mut app = pending();
        app.apply_events(vec![Event::Delta("First ".into())]);
        app.flush_stream();
        app.apply_events(vec![Event::Delta("second 🐧".into()), Event::Cancelled]);
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "First second 🐧");
        assert!(app.ui.chat.stopped && app.ui.chat.uncertain);
        assert!(!app.ui.chat.waiting && !app.ui.retry());
        assert!(app.conversation.is_none() && app.stream.is_empty());
        let now = Instant::now();
        app.ui.insert(now, "next");
        app.ui.submitted(now);
        assert!(app.ui.history[0].stopped && !app.ui.chat.stopped);
    }
    #[test]
    fn revoking_pi_edits_cancels_the_pending_action() {
        let mut app = pending();
        app.config.provider.active = crate::config::ProviderKind::Pi;
        app.config.provider.pi_project = Some("/tmp/project".into());
        app.config.provider.pi_edit = true;
        app.apply_ui_prefs();
        app.apply_events(vec![Event::Permission(crate::agy::PermissionRequest {
            title: "Pi · edit".into(),
            detail: "file".into(),
            truncated_chars: None,
        })]);
        let mut next = app.config.provider.clone();
        next.pi_edit = false;
        app.update_provider(next, true);
        assert!(!app.ui.chat.waiting && app.ui.chat.approval.is_none());
        assert!(!app.config.provider.pi_edit);
    }

    #[test]
    fn permission_prompt_requires_decision_and_clears_when_answered() {
        let mut app = pending();
        app.apply_events(vec![Event::Permission(crate::agy::PermissionRequest {
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        })]);
        assert!(matches!(
            app.ui.chat.approval,
            Some(Approval {
                ref title,
                ref detail,
                truncated_chars: None,
                ..
            }) if title == "Run command" && detail == "df -h"
        ));
        app.respond_permission(crate::agy::PermissionDecision::Deny);
        assert!(app.ui.chat.approval.is_none());
        app.apply_events(vec![Event::Permission(crate::agy::PermissionRequest {
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        })]);
        app.apply_events(vec![Event::Done]);
        assert!(app.ui.chat.approval.is_none());
    }
    #[test]
    fn limit_preserves_same_unicode_prefix_across_frames() {
        let prefix = "a".repeat(1024 * 1024 - 1);
        let mut single = pending();
        single.apply_events(vec![Event::Delta(format!("{prefix}界"))]);
        let mut split = pending();
        split.apply_events(vec![
            Event::Delta(prefix.clone()),
            Event::Delta("界".into()),
        ]);
        assert!(single.ui.chat.answer.starts_with(&prefix));
        assert!(single.ui.chat.answer.contains("Incomplete"));
        assert_eq!(single.ui.chat.answer, split.ui.chat.answer);
        assert!(single.conversation.is_none());
    }
    #[test]
    fn stale_permission_response_notifies_expired() {
        let mut app = pending();
        app.ui.chat.approval = Some(Approval {
            id: 1,
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        });
        app.respond_permission(crate::agy::PermissionDecision::Allow);
        assert!(app.ui.chat.approval.is_none());
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Approval request expired")
        );
        assert!(!app.had_always_allow);
    }
    #[test]
    fn image_turn_clears_always_allow_and_warmed_job() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.conversation = Some("prior-grant".into());
        app.had_always_allow = true;
        app.job = Some(crate::backend::Session::Agy(Box::new(
            crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
        )));
        app.warmed = true;
        app.ui.insert(now, "describe");
        app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
            jpeg_b64: "synthetic".into(),
            window_label: None,
            thumb: Box::new([1; 4]),
            dims: (0, 0),
            jpeg_bytes: 0,
        });
        app.ui.picker.active.id = "--invalid".into();
        app.submit(now);
        assert!(app.ui.sandbox());
        assert!(!app.had_always_allow);
        assert!(!app.warmed);
        assert!(app.conversation.is_none());
        assert!(app.job.is_none());
    }
    #[test]
    fn refused_turn_preserves_partial_text_and_skips_context() {
        let mut app = pending();
        app.apply_events(vec![Event::Delta("partial".into()), Event::Refused]);
        assert_eq!(app.ui.chat.answer, "partial\n\n[Stopped: request refused]");
        assert!(!app.ui.chat.waiting);
        assert!(!app.context.fresh());
        let mut empty = pending();
        empty.apply_events(vec![Event::Refused]);
        assert_eq!(empty.ui.chat.answer, "The model refused this request.");
        assert!(!empty.ui.chat.waiting);
    }
    #[test]
    fn switching_provider_while_idle_clears_session_conversation_and_grants() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.conversation = Some("prior-agy".into());
        app.had_always_allow = true;
        app.had_auto_approve = true;
        app.ui.auto_approve = true;
        app.warmed = true;
        app.stream = "partial".into();
        app.job = Some(crate::backend::Session::Agy(Box::new(
            crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
        )));
        let mut next = crate::config::Config::default();
        next.provider.active = crate::config::ProviderKind::Ollama;
        next.provider.model = Some("ollama/qwen3:4b-instruct".into());
        app.reload_config(Some(next));
        assert!(app.job.is_none());
        assert!(app.conversation.is_none());
        assert!(!app.had_always_allow);
        assert!(!app.had_auto_approve);
        assert!(!app.ui.auto_approve);
        assert!(!app.warmed);
        assert!(app.stream.is_empty());
        assert_eq!(app.ui.provider_kind, crate::config::ProviderKind::Ollama);
        assert!(app.ui.provider_local);
        assert_eq!(app.ui.provider_model.as_deref(), Some("qwen3:4b-instruct"));

        // Switching while a turn is active is deferred and does not mutate provider mid-turn.
        app.conversation = Some("ollama-turn".into());
        app.ui.insert(now, "hello");
        app.ui.submitted(now);
        app.reload_config(Some(crate::config::Config::default()));
        assert_eq!(
            app.config.provider.active,
            crate::config::ProviderKind::Ollama
        );
        assert_eq!(app.conversation.as_deref(), Some("ollama-turn"));
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Provider will switch after this reply")
        );
        app.apply_events(vec![Event::Delta("reply".into()), Event::Done]);
        assert_eq!(app.config.provider.active, crate::config::ProviderKind::Agy);
        assert!(app.conversation.is_none());
        assert!(!app.ui.carried);

        // Invalid reload while waiting keeps the invalid-config notice instead of overwriting it.
        app.ui.insert(now, "hello");
        app.ui.submitted(now);
        app.config.provider.active = crate::config::ProviderKind::Ollama;
        app.reload_config_with_reason(None, Some("Invalid config.toml; safe mode enabled"));
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Invalid config.toml; safe mode enabled")
        );
        app.apply_events(vec![Event::Delta("done".into()), Event::Done]);
        assert_eq!(app.config.provider.active, crate::config::ProviderKind::Agy);
        assert!(!app.ui.carried);
    }
    #[test]
    fn non_agy_provider_ignores_set_approval_true() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.config.provider.active = crate::config::ProviderKind::Ollama;
        app.apply_ui_prefs();
        app.set_approval(true);
        assert!(!app.ui.auto_approve);
        assert!(!app.had_auto_approve);
        assert!(!app.ui.approval_available());
        app.open_picker();
        assert!(!app.ui.picker.open);
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Model is set in Settings → Providers")
        );
    }
    #[test]
    fn unsupported_image_submit_preserves_session_draft_and_attachment() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.config.provider.active = crate::config::ProviderKind::OpenCode;
        app.conversation = Some("keep-me".into());
        app.ui.insert(now, "describe this");
        app.ui.attachment = Attachment::Ready(crate::capture::Screenshot {
            jpeg_b64: "synthetic".into(),
            window_label: None,
            thumb: Box::new([1; 4]),
            dims: (1, 1),
            jpeg_bytes: 1,
        });
        app.submit(now);
        assert_eq!(app.ui.turn, 0);
        assert_eq!(app.ui.draft.text, "describe this");
        assert!(matches!(app.ui.attachment, Attachment::Ready(_)));
        assert_eq!(app.conversation.as_deref(), Some("keep-me"));
        assert!(!app.ui.chat.waiting);
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("OpenCode lacks image support; remove it first")
        );
    }
    #[test]
    fn transport_failure_preserves_partial_stream_without_context() {
        let mut app = pending();
        app.apply_events(vec![
            Event::Delta("partial output".into()),
            Event::Failed("connection reset".into()),
        ]);
        assert!(!app.ui.chat.waiting);
        assert!(!app.ui.chat.error);
        assert!(app.ui.chat.uncertain);
        assert!(app.conversation.is_none());
        assert!(!app.context.fresh());
        assert_eq!(
            app.ui.chat.answer,
            "partial output\n\n[Interrupted — response incomplete: connection reset]"
        );

        let mut with_tool = pending();
        with_tool.ui.chat.had_tool = true;
        with_tool.apply_events(vec![
            Event::Delta("step 1".into()),
            Event::End("EOF".into()),
        ]);
        assert!(!with_tool.ui.chat.waiting);
        assert!(with_tool.ui.chat.uncertain);
        assert_eq!(
            with_tool.ui.chat.answer,
            "step 1\n\n[Interrupted after tool activity; actions may already have run. Next message starts a new session.\nEOF]"
        );

        let mut empty = pending();
        empty.apply_events(vec![Event::Failed("boom".into())]);
        assert!(empty.ui.chat.error);
        assert_eq!(empty.ui.chat.answer, "boom");
    }
    #[test]
    fn open_picker_supports_minimum_panel_width() {
        let mut app = App::new(Ui::new(Style::load(), Instant::now()));
        app.ui.style.panel_width = 420.;
        app.ui.picker.groups = crate::models::parse("helium-low Helium (Low)");
        app.open_picker();
        assert!(app.ui.picker.open && app.ui.expanded());
        assert!(app.ui.notice.is_none());
    }
    #[test]
    fn automatic_approval_requires_sandbox_in_both_toggle_orders() {
        let mut app = App::new(Ui::new(Style::load(), Instant::now()));
        app.set_sandbox(false);
        app.set_approval(true);
        assert!(app.ui.auto_approve && app.ui.sandbox());
        app.set_sandbox(false);
        assert!(app.ui.auto_approve && app.ui.sandbox());
        app.set_approval(false);
        assert!(!app.ui.sandbox());
        app.set_sandbox(true);
        app.set_approval(true);
        app.set_approval(false);
        assert!(app.ui.sandbox());
    }

    #[test]
    fn sandbox_defaults_follow_provider_and_new_chat_only() {
        let mut app = App::new(Ui::new(Style::test_default(), Instant::now()));
        let mut cfg = crate::config::Config::default();
        cfg.provider.active = crate::config::ProviderKind::Ollama;
        app.reload_config(Some(cfg.clone()));
        app.reset_chat(Style::test_default());
        assert!(app.ui.sandbox());
        cfg.provider.active = crate::config::ProviderKind::Agy;
        app.reload_config(Some(cfg.clone()));
        assert!(!app.ui.sandbox());
        cfg.sandbox_default = true;
        app.reload_live_config(Some(cfg.clone()), None);
        assert!(!app.ui.sandbox());
        app.reset_chat(Style::test_default());
        assert!(app.ui.sandbox());
        cfg.sandbox_default = false;
        app.reload_live_config(Some(cfg), None);
        assert!(app.ui.sandbox());
        app.reset_chat(Style::test_default());
        assert!(!app.ui.sandbox());
        app.reload_config(None);
        app.reset_chat(Style::test_default());
        app.set_sandbox(false);
        app.set_approval(true);
        assert!(app.ui.sandbox() && !app.ui.auto_approve);
        app.reload_config(Some(Default::default()));
        assert!(!app.ui.sandbox());
    }

    #[test]
    fn sandbox_toggle_is_independent_and_resets_safely() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.ui.set_expanded(now, true);
        assert!(!app.ui.sandbox());
        assert!(app.ui.sandbox_available());
        app.set_sandbox(true);
        assert!(app.ui.sandbox());
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Sandbox on — restarts backend")
        );
        app.set_sandbox(false);
        assert!(!app.ui.sandbox());
        assert!(!app.ui.auto_approve);
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Sandbox off (no OS isolation) — restarts backend")
        );
        app.set_sandbox(true);
        app.reset_chat(Style::load());
        assert!(!app.ui.sandbox());

        app.config.provider.active = crate::config::ProviderKind::Ollama;
        app.apply_ui_prefs();
        assert!(app.ui.sandbox());
        assert!(!app.ui.sandbox_available());
    }
    #[test]
    fn invalid_reload_revokes_always_allow_session() {
        let mut waiting = pending();
        waiting.had_always_allow = true;
        waiting.job = Some(crate::backend::Session::Agy(Box::new(
            crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
        )));
        waiting.reload_config_with_reason(None, Some("Invalid config.toml; safe mode enabled"));
        assert!(waiting.job.is_none());
        assert!(waiting.conversation.is_none());
        assert!(!waiting.had_always_allow);
        assert!(!waiting.ui.chat.waiting);
        assert!(!waiting.ui.retry());
        assert_eq!(
            waiting.ui.chat.answer,
            "Stopped because the configuration is invalid."
        );
        assert_eq!(
            waiting.ui.notice.map(|(msg, _)| msg),
            Some("Invalid config.toml; safe mode enabled")
        );

        let now = Instant::now();
        let mut idle = App::new(Ui::new(Style::load(), now));
        idle.conversation = Some("idle-grant".into());
        idle.had_always_allow = true;
        idle.job = Some(crate::backend::Session::Agy(Box::new(
            crate::agy::Job::launch(std::process::Command::new("cat")).unwrap(),
        )));
        idle.reload_config_with_reason(None, None);
        assert!(idle.job.is_none());
        assert!(idle.conversation.is_none());
        assert!(!idle.had_always_allow);
    }
    #[test]
    fn taint_latch_survives_sandbox_toggle_and_revoke_until_image_reset() {
        let make_shot = || {
            Attachment::Ready(crate::capture::Screenshot {
                jpeg_b64: "synthetic".into(),
                window_label: None,
                thumb: Box::new([1; 4]),
                dims: (1, 1),
                jpeg_bytes: 1,
            })
        };

        let now = Instant::now();
        let mut after_sandbox = App::new(Ui::new(Style::load(), now));
        after_sandbox.ui.sandbox_requested = true;
        after_sandbox.conversation = Some("tainted-sandbox".into());
        // DRP-002: disabling sandbox mid-conversation is blocked.
        after_sandbox.set_sandbox(false);
        assert!(after_sandbox.ui.sandbox());
        after_sandbox
            .context
            .complete("prior", &"x".repeat(96 * 1024));
        assert!(after_sandbox.context.fresh());
        after_sandbox.had_always_allow = true;
        after_sandbox.ui.insert(now, "describe");
        after_sandbox.ui.attachment = make_shot();
        after_sandbox.ui.picker.active.id = "--invalid".into();
        after_sandbox.submit(now);
        assert!(after_sandbox.conversation.is_none());
        assert!(!after_sandbox.context.fresh());
        assert!(!after_sandbox.had_always_allow);

        let mut after_revoke = App::new(Ui::new(Style::load(), now));
        after_revoke.conversation = Some("tainted-revoke".into());
        after_revoke
            .context
            .complete("prior", &"x".repeat(96 * 1024));
        assert!(after_revoke.context.fresh());
        after_revoke.had_always_allow = true;
        after_revoke.revoke_grants();
        assert!(after_revoke.had_always_allow);
        after_revoke.ui.insert(now, "describe");
        after_revoke.ui.attachment = make_shot();
        after_revoke.ui.picker.active.id = "--invalid".into();
        after_revoke.submit(now);
        assert!(after_revoke.conversation.is_none());
        assert!(!after_revoke.context.fresh());
        assert!(!after_revoke.had_always_allow);
    }
    #[test]
    fn finish_abandoned_marks_uncertain_after_tool_activity() {
        let mut with_tool = pending();
        with_tool.ui.chat.had_tool = true;
        with_tool.stream = "partial".into();
        with_tool.stream_dirty = true;
        with_tool.finish_abandoned("stopped".into(), true);
        assert!(with_tool.conversation.is_none());
        assert!(with_tool.stream.is_empty());
        assert!(!with_tool.stream_dirty);
        assert!(!with_tool.ui.chat.waiting);
        assert!(with_tool.ui.chat.uncertain);
        assert!(!with_tool.ui.chat.error);
        assert!(!with_tool.ui.retry());
        assert_eq!(with_tool.ui.chat.answer, "stopped");

        let mut without_tool = pending();
        without_tool.finish_abandoned("failed".into(), true);
        assert!(!without_tool.ui.chat.uncertain);
        assert!(without_tool.ui.chat.error);
        assert!(without_tool.ui.retry());
        assert_eq!(without_tool.ui.chat.answer, "failed");
    }

    #[test]
    fn had_tool_callers_mark_uncertain_without_retry() {
        // 1) Invalid config reload during active always-allow turn after tool call.
        let mut cfg_app = pending();
        cfg_app.ui.chat.had_tool = true;
        cfg_app.had_always_allow = true;
        cfg_app.conversation = Some("c1".into());
        cfg_app.reload_config_with_reason(None, Some("Invalid config.toml; safe mode enabled"));
        assert!(cfg_app.ui.chat.uncertain);
        assert!(!cfg_app.ui.retry());
        assert!(cfg_app.conversation.is_none());

        // 2) Stream overflow at 1 MiB after tool call.
        let mut ovf_app = pending();
        ovf_app.ui.chat.had_tool = true;
        ovf_app.stream = "x".repeat(1024 * 1024 - 2);
        ovf_app.conversation = Some("c2".into());
        ovf_app.apply_events(vec![Event::Delta("overflow".into())]);
        assert!(ovf_app.ui.chat.uncertain);
        assert!(!ovf_app.ui.retry());
        assert!(ovf_app.conversation.is_none());

        // 3) Permission send error after tool call (closed job input).
        let mut perm_app = pending();
        perm_app.ui.chat.had_tool = true;
        perm_app.conversation = Some("c3".into());
        perm_app
            .ui
            .set_approval_prompt("Run command".into(), "ls".into(), None);
        perm_app.job = None;
        perm_app.respond_permission(crate::agy::PermissionDecision::Allow);
        // 3) Permission send error after tool call is handled via finish_abandoned
        //    (real closed-pipe Err tested when Protocol has an active pending request).
        let mut perm_err_app = pending();
        perm_err_app.ui.chat.had_tool = true;
        perm_err_app.conversation = Some("c4".into());
        perm_err_app
            .ui
            .set_approval_prompt("Run command".into(), "ls".into(), None);
        perm_err_app.finish_abandoned("Approval could not be sent: broken pipe".into(), true);
        assert!(!perm_err_app.ui.chat.waiting);
        assert!(perm_err_app.ui.chat.uncertain);
        assert!(!perm_err_app.ui.retry());
        assert!(perm_err_app.conversation.is_none());
    }

    #[test]
    fn finish_abandoned_marks_running_steps_failed() {
        let mut app = pending();
        app.ui.chat.record_tool_step(
            crate::agy::ToolInfo {
                verb: "Run".into(),
                target: "ls".into(),
                raw_command: "ls".into(),
                args_preview: String::new(),
            },
            Instant::now(),
        );
        assert_eq!(app.ui.chat.steps.len(), 1);
        assert_eq!(app.ui.chat.steps[0].status, crate::ui::ToolStatus::Running);
        app.finish_abandoned("broken pipe".into(), true);
        assert_eq!(app.ui.chat.steps[0].status, crate::ui::ToolStatus::Failed);
        assert!(app.ui.chat.steps[0].failed_at.is_some());
    }

    #[test]
    fn set_approval_and_set_sandbox_refuse_while_waiting() {
        let mut app = pending();
        app.ui.sandbox_requested = false;
        assert!(!app.ui.auto_approve);
        assert!(!app.ui.sandbox());
        app.set_approval(true);
        assert!(!app.ui.auto_approve);
        assert!(app.ui.chat.waiting);
        app.set_sandbox(true);
        assert!(!app.ui.sandbox());
        assert!(app.ui.chat.waiting);

        // Mid-turn invalid config reload still abandons and enforces sandbox.
        app.reload_config_with_reason(None, Some("Invalid config.toml; safe mode enabled"));
        assert!(!app.ui.chat.waiting);
        assert!(app.ui.sandbox());
        assert!(!app.ui.auto_approve);
    }

    proptest::proptest! {
        #[test]
        fn app_stateful_security_and_bounds_invariants(
            ops in proptest::collection::vec(0u8..7, 0..32),
        ) {
            let now = Instant::now();
            let mut app = App::new(Ui::new(Style::test_default(), now));
            for op in ops {
                match op {
                    0 => app.set_approval(true),
                    1 => app.set_approval(false),
                    2 => app.set_sandbox(false),
                    3 => app.set_sandbox(true),
                    4 => app.apply_events(vec![Event::Delta("chunk ".into())]),
                    5 => app.apply_events(vec![Event::Cancelled]),
                    _ => app.reload_config(None),
                }
                proptest::prop_assert!(app.stream.len() <= 1024 * 1024);
                if app.ui.auto_approve {
                    proptest::prop_assert!(app.ui.sandbox());
                }
                if !app.ui.provider_kind.supports_approvals() {
                    proptest::prop_assert!(!app.ui.auto_approve);
                    proptest::prop_assert!(app.ui.sandbox());
                }
                if !app.ui.chat.waiting {
                    proptest::prop_assert!(app.ui.chat.approval.is_none());
                }
            }
        }

        #[test]
        fn validate_endpoint_url_idempotent_and_http_requires_loopback(
            raw in "[a-zA-Z0-9:/._\\[\\]-]{0,80}"
        ) {
            use crate::config::{is_loopback_endpoint, validate_endpoint_url};
            if let Ok(norm) = validate_endpoint_url(&raw) {
                let again = validate_endpoint_url(&norm);
                proptest::prop_assert_eq!(again.as_deref(), Ok(norm.as_str()));
                if norm.starts_with("http://") {
                    proptest::prop_assert!(is_loopback_endpoint(&norm));
                }
            }
        }

        #[test]
        fn config_editable_roundtrip_preserves_protected_rules(
            extra in proptest::collection::vec("[a-zA-Z0-9_-]{1,16}", 0..8),
            auto_approve in proptest::bool::ANY,
            corner in 16u8..=32,
        ) {
            use crate::config::{Appearance, Config, PROTECTED};
            let cfg = Config {
                auto_approve_default: auto_approve,
                ignore_windows: extra.clone(),
                appearance: Some(Appearance {
                    corner_radius: corner,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let encoded = toml::to_string(&cfg).unwrap();
            let parsed = Config::parse(&encoded).unwrap();
            for p in PROTECTED {
                proptest::prop_assert!(parsed.ignore_windows.iter().any(|x| x == p));
            }
            proptest::prop_assert_eq!(parsed.auto_approve_default, auto_approve);
        }
    }

    #[test]
    fn flush_stream_appends_steadily_without_triggering_flicker_pulse() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::test_default(), now));
        app.ui.insert(now, "hello");
        app.ui.submitted(now);
        app.stream.push_str("First chunk");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "First chunk");
        assert!(!app.ui.motion.stream_reveal.active(now));
        let rev = app.ui.revision;
        app.stream.push_str(" — second chunk");
        app.stream_dirty = true;
        app.flush_stream();
        assert_eq!(app.ui.chat.answer, "First chunk — second chunk");
        assert_eq!(app.ui.revision, rev + 1);
        assert!(!app.ui.motion.stream_reveal.active(now));
    }
}
