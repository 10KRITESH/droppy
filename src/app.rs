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
        (crate::config::ProviderKind::Pi, true) => "Pi lacks image support; remove it first",
        (_, true) => "Provider lacks image support; remove it first",
        (crate::config::ProviderKind::OpenCode, false) => {
            "OpenCode does not support image attachments"
        }
        (crate::config::ProviderKind::Codex, false) => "Codex does not support image attachments",
        (crate::config::ProviderKind::Claude, false) => "Claude does not support image attachments",
        (crate::config::ProviderKind::Pi, false) => "Pi does not support image attachments",
        (_, false) => "Provider does not support image attachments",
    }
}

pub struct App {
    pub config: crate::config::Config,
    pub discovery: Option<crate::models::Discovery>,
    pub warmed: bool,
    pub context: crate::context::Context,
    pub stream: String,
    pub stream_changed: bool,
    pub stream_dirty: bool,
    pub job: Option<crate::backend::Session>,
    pub stopping: Option<crate::worker::Worker<()>>,
    pending_provider: Option<crate::config::ProviderConfig>,
    deferred: Option<Option<crate::capture::Screenshot>>,
    had_auto_approve: bool,
    had_always_allow: bool,
    pub conversation: Option<String>,
    pub ui: Ui,
    pub copied_at: Option<Instant>,
    pub saving: Option<crate::worker::Worker<bool>>,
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
            deferred: None,
            had_auto_approve: false,
            had_always_allow: false,
            discovery: None,
            warmed: false,
            context: Default::default(),
            stream: String::new(),
            stream_changed: false,
            stream_dirty: false,
            conversation: None,
            ui,
            copied_at: None,
            saving: None,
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
        let visible = &self.stream;
        sanitize_into(&mut self.ui.chat.answer, visible, MAX_ANSWER_CHARS);
        self.ui.revision += 1;
    }

    pub fn stop_job_async(&mut self) {
        self.deferred = None;
        if let Some(job) = self.job.take() {
            let prev = self.stopping.take();
            let handoff = std::sync::Arc::new(std::sync::Mutex::new(Some((prev, job))));
            let moved = handoff.clone();
            match crate::worker::Worker::spawn("droppy-stop", move || {
                let Some((prev, job)) = moved.lock().ok().and_then(|mut g| g.take()) else {
                    return;
                };
                if let Some(prev) = prev {
                    let _ = prev.join();
                }
                job.shutdown();
            }) {
                Ok(worker) => self.stopping = Some(worker),
                Err(_) => {
                    crate::log::line("agy: stop worker failed to spawn");
                    if let Some((prev, job)) = handoff.lock().ok().and_then(|mut g| g.take()) {
                        self.stopping = prev;
                        job.kill_async();
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn reload_config(&mut self, config: Option<crate::config::Config>) {
        self.reload_config_with_reason(config, None);
    }

    pub fn reload_config_with_reason(
        &mut self,
        config: Option<crate::config::Config>,
        reason: Option<&'static str>,
    ) {
        if config.is_none() {
            let had_deferred = self.deferred.is_some();
            if self.ui.auto_approve || !self.ui.sandbox || had_deferred {
                self.set_approval(false);
                self.set_sandbox(true);
                if self.ui.chat.waiting || had_deferred {
                    self.abandon_session();
                    self.stream.clear();
                    self.ui.answered(
                        "Stopped because the configuration is invalid.".into(),
                        false,
                    );
                }
            }
            if let Some(reason) = reason {
                self.ui.notify(reason);
            }
            self.dirty = true;
        }
        let mut next = config.unwrap_or_default();
        let provider = std::mem::replace(&mut next.provider, self.config.provider.clone());
        self.config = next;
        self.update_provider(provider, reason.is_none());
        self.apply_permission_timeout();
        self.apply_ui_prefs();
    }

    fn update_provider(&mut self, provider: crate::config::ProviderConfig, notify: bool) {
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
            self.config.provider = provider;
            self.apply_ui_prefs();
        }
    }

    pub fn reset_provider_session(&mut self) {
        self.abandon_session();
        self.stream.clear();
        self.ui.picker.open = false;
        self.dirty = true;
    }

    pub fn apply_ui_prefs(&mut self) {
        self.ui.show_tool_activity = self.config.show_tool_activity;
        self.ui.auto_scroll = self.config.auto_scroll;
        self.ui.show_attachment_size = self.config.show_attachment_size;
        self.ui.provider_kind = self.config.provider.active;
        self.ui.provider_local = self.config.provider.is_local();
        self.ui.provider_model = self
            .config
            .provider
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|m| {
                let trimmed = m.trim_end_matches('/');
                trimmed.rsplit('/').next().unwrap_or(trimmed).to_owned()
            })
            .filter(|s| !s.is_empty());
        if !self.config.provider.active.supports_approvals() {
            self.ui.auto_approve = false;
            self.ui.sandbox = true;
            self.had_auto_approve = false;
        }
    }

    pub fn active_grant_count(&self) -> usize {
        self.job
            .as_ref()
            .map_or(0, crate::backend::Session::always_allow_count)
    }

    pub fn revoke_grants(&mut self) {
        self.had_always_allow = false;
        if let Some(job) = self.job.as_mut() {
            job.revoke_always_allow();
        }
        self.ui.notify("Session grants revoked");
        self.dirty = true;
    }

    pub fn apply_permission_timeout(&mut self) {
        let timeout =
            std::time::Duration::from_secs(u64::from(self.config.permission_timeout_mins) * 60);
        if let Some(job) = self.job.as_mut() {
            job.set_permission_timeout(timeout);
        }
    }

    pub fn set_approval(&mut self, enabled: bool) {
        if enabled && !self.config.provider.active.supports_approvals() {
            self.ui.auto_approve = false;
            self.had_auto_approve = false;
            return;
        }
        if self.ui.auto_approve != enabled {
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
        if !self.config.provider.active.supports_approvals() {
            self.ui.sandbox = true;
            return;
        }
        if self.ui.sandbox != enabled {
            self.stop_job_async();
            self.warmed = false;
            self.had_always_allow = false;
            self.ui.sandbox = enabled;
            self.ui.pressed = Hit::None;
            self.ui.notify(if enabled {
                "Sandbox on — restarts backend"
            } else {
                "Sandbox off — restarts backend"
            });
            self.dirty = true;
        }
    }

    pub fn ensure_session(&mut self) -> Result<()> {
        self.activate_pending();
        if self.job.is_none() {
            let mut job = crate::backend::Session::start(
                &self.config.provider,
                &self.ui.picker.active.id,
                self.conversation.as_deref(),
                self.ui.auto_approve,
                self.ui.sandbox,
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
    // A killed local client cannot confirm remote cancellation. Never resume that ID.
    fn abandon_session(&mut self) {
        self.ui.auto_approve = false;
        self.ui.chat.approval = None;
        self.ui.approval_expanded = false;
        self.ui.approval_page = 0;
        self.ui.approval_focus = crate::ui::Hit::None;
        self.had_auto_approve = false;
        self.had_always_allow = false;
        self.stop_job_async();
        self.conversation = None;
        self.context = Default::default();
        self.ui.carried = false;
        self.stream_dirty = false;
        self.stream_changed = false;
        self.warmed = false;
        self.dirty = true;
    }

    pub fn reset_chat(&mut self, style: Style) {
        self.ui.reset_chat(style);
        self.activate_pending();
        self.paste = None;
        self.had_auto_approve = false;
        self.had_always_allow = false;
        self.conversation = None;
        self.context = Default::default();
        self.stream.clear();
        self.stream_changed = false;
        self.stream_dirty = false;
        self.stop_job_async();
        self.discovery = None;
        self.copied_at = None;
        self.warmed = false;
        self.dirty = true;
    }

    pub fn cancel_turn(&mut self) {
        // Include the newest delta even if Wayland has not painted it yet.
        let partial = std::mem::take(&mut self.stream);
        self.abandon_session();
        if partial.trim().is_empty() {
            if self.ui.chat.had_tool {
                self.ui.answered_uncertain(
                    "Stopped locally. Actions may have run. The next message starts a new session."
                        .into(),
                );
            } else {
                self.ui.answered(
                    "Stopped locally. The next message starts a new session.".into(),
                    false,
                );
            }
        } else {
            self.ui.answered_uncertain(partial);
            self.ui.chat.stopped = true;
        }
        self.activate_pending();
    }

    pub fn submit(&mut self, now: Instant) {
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
        if !self.ui.expanded() && matches!(self.ui.attachment, Attachment::Ready(_)) {
            self.ui.set_expanded(now, true);
            self.ui.notify("Review attachment, then press Enter");
            self.dirty = true;
            return;
        }
        let shot = self.ui.attachment.take_ready();
        if shot.is_some()
            && (self.ui.auto_approve || self.had_auto_approve || self.has_always_allow())
        {
            // Never carry an auto-approved or always-allow conversation history into an image turn,
            // including an idle safe-mode job that already resumed the old conversation.
            self.ui.auto_approve = false;
            self.had_auto_approve = false;
            self.had_always_allow = false;
            self.stop_job_async();
            self.warmed = false;
            self.conversation = None;
            self.context = Default::default();
        } else if shot.is_some() {
            self.set_approval(false);
        }
        self.stream.clear();
        self.stream_dirty = false;
        self.stream_changed = false;
        self.ui.submitted(now);
        self.dirty = true;
        if self.stopping.is_some() {
            self.deferred = Some(shot);
            return;
        }
        self.send_turn(shot);
    }
    fn send_turn(&mut self, shot: Option<crate::capture::Screenshot>) {
        let result = self.ensure_session().and_then(|()| {
            let job = self.job.as_mut().context("Session unavailable")?;
            let base_prompt = self.context.prompt(&self.ui.chat.question);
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
            self.abandon_session();
            self.ui.answered(format!("{e:#}"), true)
        }
    }
    pub fn check_job(&mut self) {
        self.activate_pending();
        if self
            .stopping
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            let _ = self.stopping.take().unwrap().join();
            if let Some(shot) = self.deferred.take() {
                self.send_turn(shot);
            }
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
                self.ui.chat.approval = None;
                self.ui.approval_expanded = false;
                self.ui.approval_page = 0;
                self.ui.approval_focus = crate::ui::Hit::None;
                crate::log::line("approval: allowed");
            }
            Ok(crate::agy::PermissionOutcome::AlwaysAllowed) => {
                self.ui.chat.approval = None;
                self.ui.approval_expanded = false;
                self.ui.approval_page = 0;
                self.ui.approval_focus = crate::ui::Hit::None;
                self.had_always_allow = true;
                crate::log::line("approval: always allowed");
            }
            Ok(crate::agy::PermissionOutcome::AllowedOnceUnscoped) => {
                self.ui.chat.approval = None;
                self.ui.approval_expanded = false;
                self.ui.approval_page = 0;
                self.ui.approval_focus = crate::ui::Hit::None;
                self.ui.notify("Allowed once (cannot scope)");
                crate::log::line("approval: allowed once (not scopeable)");
            }
            Ok(crate::agy::PermissionOutcome::Denied) => {
                self.ui.chat.approval = None;
                self.ui.approval_expanded = false;
                self.ui.approval_page = 0;
                self.ui.approval_focus = crate::ui::Hit::None;
                crate::log::line("approval: denied");
            }
            Ok(crate::agy::PermissionOutcome::Stale) => {
                self.ui.chat.approval = None;
                self.ui.approval_expanded = false;
                self.ui.approval_page = 0;
                self.ui.approval_focus = crate::ui::Hit::None;
                self.ui.notify("Approval request expired");
                crate::log::line("approval: stale request");
            }
            Err(e) => {
                crate::log::line("approval: could not send decision");
                self.abandon_session();
                self.stream.clear();
                self.stream_dirty = false;
                self.ui
                    .answered(format!("Approval could not be sent: {e:#}"), true);
            }
        }
        self.dirty = true;
    }
    fn apply_events(&mut self, events: Vec<crate::agy::Event>) {
        use crate::agy::Event;
        for ev in events {
            match ev {
                Event::Conversation(id) => self.conversation = Some(id),
                Event::Delta(text) if self.ui.chat.waiting => {
                    self.stream_changed = true;
                    let remaining = (1024 * 1024usize).saturating_sub(self.stream.len());
                    let end = text.floor_char_boundary(remaining.min(text.len()));
                    self.stream.push_str(&text[..end]);
                    if end < text.len() {
                        self.abandon_session();
                        self.stream.push_str("\n\n[Incomplete response at 1 MiB. The next message starts a new session.]");
                        self.ui.answered(std::mem::take(&mut self.stream), false);
                        break;
                    }
                    self.stream_dirty = true;
                    self.dirty = true;
                }
                Event::Tool if self.ui.chat.waiting => {
                    self.ui.tool = true;
                    self.ui.chat.had_tool = true;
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
                    if text.trim().is_empty() {
                        text = "Completed without a text reply.".into()
                    }
                    self.context.complete(&self.ui.chat.question, &text);
                    self.stream.clear();
                    self.stream_dirty = false;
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
                    if text.trim().is_empty() {
                        text = "The model refused this request.".into();
                    } else {
                        text.push_str("\n\n[Stopped: request refused]");
                    }
                    self.stream.clear();
                    self.stream_dirty = false;
                    self.ui.answered(text, false);
                    self.dirty = true;
                }
                Event::Cancelled if self.ui.chat.waiting => {
                    self.cancel_turn();
                    break;
                }
                Event::Failed(reason) | Event::End(reason) => {
                    crate::log::line("agy: session ended with an error");
                    let partial = std::mem::take(&mut self.stream);
                    self.stream_dirty = false;
                    if self.ui.chat.waiting {
                        let had_tool = self.ui.chat.had_tool;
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
        if self.config.provider.active != crate::config::ProviderKind::Agy {
            self.ui.notify("Model is set in Settings → Providers");
            self.dirty = true;
            return;
        }
        self.ui.set_expanded(Instant::now(), true);
        self.ui.picker.open = true;
        self.ui.picker.right = false;
        self.ui.picker.align();
        if self.discovery.is_none() && self.ui.picker.groups.is_empty() {
            self.discover()
        }
        self.dirty = true;
    }
    pub fn discover(&mut self) {
        self.discovery = crate::models::Discovery::start().ok();
        self.ui.refreshing = self.discovery.is_some();
        self.ui.picker.failed = self.discovery.is_none();
        if self.ui.picker.failed {
            crate::log::line("models: discovery failed to start");
        }
        self.dirty = true;
    }
    pub fn check_models(&mut self) {
        if self
            .saving
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            if !self.saving.take().unwrap().join().unwrap_or(false) {
                self.ui.notify("Model changed but not saved");
                crate::log::line("models: could not persist selection");
            }
            self.dirty = true;
        }
        if let Some(model_job) = &mut self.discovery {
            match model_job.check() {
                Ok(None) => return,
                Ok(Some(groups)) => {
                    self.ui.picker.groups = groups;
                    self.ui.picker.failed = false;
                    self.ui.picker.align();
                }
                Err(e) => {
                    crate::log::line(&format!("models: discovery failed: {e:#}"));
                    self.ui.picker.failed = true;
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
    fn sandbox_toggle_is_independent_and_resets_safely() {
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::load(), now));
        app.ui.set_expanded(now, true);
        assert!(app.ui.sandbox);
        assert!(app.ui.sandbox_available());
        app.set_sandbox(false);
        assert!(!app.ui.sandbox);
        assert!(!app.ui.auto_approve);
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Sandbox off — restarts backend")
        );
        app.set_sandbox(true);
        assert_eq!(
            app.ui.notice.map(|(msg, _)| msg),
            Some("Sandbox on — restarts backend")
        );
        app.set_sandbox(false);
        app.reset_chat(Style::load());
        assert!(app.ui.sandbox);

        app.set_sandbox(false);
        assert!(!app.ui.sandbox);
        app.config.provider.active = crate::config::ProviderKind::Ollama;
        app.apply_ui_prefs();
        assert!(app.ui.sandbox);
        assert!(!app.ui.sandbox_available());
    }
}
