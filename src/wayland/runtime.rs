//! Event-loop helpers for frame submission, background polling, timeouts, and IPC.
use super::*;
use crate::worker::Worker;
use std::process::{Command, Stdio};

impl State {
    fn caret_blink_deadline(&self, now: Instant) -> Option<Instant> {
        (!self.app.ui.closing()
            && !self.app.ui.picker.open
            && !self.app.ui.quick_picker_open
            && self.app.ui.draft.range().is_empty())
        .then(|| {
            now + Duration::from_millis(530)
                .saturating_sub(now.saturating_duration_since(self.caret_timer))
        })
    }

    pub(super) fn open_settings(&mut self, now: Instant) {
        if self.settings.is_some() {
            self.app.ui.notify("Settings is already open");
            return;
        }
        let Ok(path) = std::env::current_exe().map(|exe| exe.with_file_name("droppy-settings"))
        else {
            self.app.ui.notify("Cannot locate droppy settings");
            return;
        };
        if !path.is_file() {
            self.app.ui.notify("droppy settings is not installed");
            return;
        }
        // Keep the independent settings window alive if the overlay exits.
        match Worker::spawn("droppy-settings", move || {
            Command::new(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        }) {
            Ok(worker) => {
                self.settings = Some(worker);
                self.dismiss(now);
            }
            Err(_) => self.app.ui.notify("Cannot launch droppy settings"),
        }
    }

    fn check_helpers(&mut self) {
        if self.settings.as_ref().is_some_and(Worker::is_finished)
            && let Some(worker) = self.settings.take()
            && !worker.join().unwrap_or(false)
        {
            crate::log::line("settings: launch failed or window exited with an error");
        }
        if self.notification.as_ref().is_some_and(Worker::is_finished)
            && let Some(worker) = self.notification.take()
        {
            let _ = worker.join();
        }
    }

    pub(super) fn can_repeat(&self, key: u32) -> bool {
        if matches!(key, 1 | 28 | 96) || (key == 57 && self.app.ui.approval_focus != Hit::None) {
            return false;
        }
        let Some(raw_code) = key.checked_add(8) else {
            return false;
        };
        self.keyboard.as_ref().is_some_and(|s| {
            !s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE)
                && !s.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE)
                && !s.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE)
                && s.get_keymap().key_repeats(xkb::Keycode::new(raw_code))
        })
    }

    pub(super) fn tick_background(&mut self, view_present: bool, now: Instant) {
        if !view_present || self.app.ui.closing() {
            self.app.paste = None;
        } else if let Some(outcome) = PasteJob::finish(&mut self.app.paste, &self.app.ui.draft) {
            match outcome {
                PasteOutcome::Text(text) => self.app.ui.insert(now, &text),
                PasteOutcome::Oversize => self.app.ui.notify("Paste exceeds 8192-byte limit"),
                PasteOutcome::TooLarge => self.app.ui.notify("Clipboard exceeds 64 KiB limit"),
                PasteOutcome::Empty => self.app.ui.notify("Clipboard has no text"),
                PasteOutcome::HelperMissing => self.app.ui.notify("wl-paste is not installed"),
                PasteOutcome::Timeout => self.app.ui.notify("Clipboard paste timed out"),
                PasteOutcome::Failed => self.app.ui.notify("Clipboard paste failed"),
                PasteOutcome::Changed => self.app.ui.notify("Draft changed; paste discarded"),
            }
            self.app.dirty = true;
        }
        let action = CopyJob::finish(&mut self.app.copy);
        self.finish_copy(action, now);
        self.app.opener.reap();
        if let Some(copied_at) = self.app.copied_at
            && now.saturating_duration_since(copied_at) >= Duration::from_millis(1500)
        {
            self.app.copied_at = None;
            self.app.ui.copied_block = None;
            self.app.dirty = true;
        }
        if view_present
            && self
                .caret_blink_deadline(now)
                .is_some_and(|deadline| now >= deadline)
        {
            self.caret_timer = now;
            self.app.ui.caret_on = !self.app.ui.caret_on;
            self.app.dirty = true;
        }
        self.check_helpers();
        let waiting = self.app.ui.chat.waiting;
        let approval = self.app.ui.chat.approval.as_ref().map(|a| a.id);
        self.app.check_job();
        // Only notify on transitions. Never pass model, message or tool data to the desktop.
        if self.notification.is_none()
            && let Some(text) = self.background_notice(view_present, waiting, approval)
        {
            self.notification = Worker::spawn("droppy-notify", move || {
                let mut cmd = Command::new("notify-send");
                cmd.args(["--app-name=droppy", "droppy", text]);
                if crate::agy::run_stdout_bounded(cmd, 1024, Duration::from_secs(3)).is_err() {
                    crate::log::line("notifications: notify-send failed");
                }
            })
            .ok();
        }
        self.app.check_models();
        // Warm once per conversation. An idle failure is retried only on submission.
        if self.app.config.prewarm_session
            && view_present
            && self.app.stopping.is_none()
            && !self.app.warmed
            && !self.app.ui.closing()
            && !self.app.ui.picker.open
            && !self.app.ui.quick_picker_open
        {
            self.app.warmed = true;
            if self.app.ensure_session().is_err() {
                crate::log::line("agy: session warmup failed");
            }
        }
        if let Some((key, when)) = self.repeat
            && now >= when
        {
            if self.can_repeat(key) {
                self.press(key);
                self.repeat = self.period.map(|delay| (key, now + delay));
            } else {
                self.repeat = None;
            }
        }
    }

    pub(super) fn background_notice(
        &self,
        view_present: bool,
        was_waiting: bool,
        previous_approval: Option<u64>,
    ) -> Option<&'static str> {
        let ui = &self.app.ui;
        if (view_present && !ui.closing()) || !was_waiting {
            return None;
        }
        if !ui.chat.waiting {
            return self
                .app
                .config
                .notify_on_finish
                .then_some("Background task ended");
        }
        if self.app.config.notify_on_permission
            && ui
                .chat
                .approval
                .as_ref()
                .is_some_and(|a| previous_approval != Some(a.id))
        {
            return Some("A task needs your approval");
        }
        None
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn render_frame(
        &mut self,
        view: &mut Option<View>,
        canvas: &mut Pixmap,
        face: &mut font::Font,
        comp: &wl_compositor::WlCompositor,
        q: &QueueHandle<State>,
        grab_manager: &Option<GrabManager>,
        focus: &mut Option<grab::HyprlandFocusGrabV1>,
        now: Instant,
    ) {
        let Some(View {
            surface,
            buffers,
            pixels,
            ..
        }) = view
        else {
            return;
        };
        if !self.configured || !self.app.dirty || self.frame {
            return;
        }
        let Some(i) = buffers
            .iter()
            .position(|(_, busy)| !busy.load(std::sync::atomic::Ordering::Relaxed))
        else {
            return;
        };
        self.app.flush_stream();
        let mut b = self.layout.draw(canvas, face, &self.app.ui, now);
        if self.app.ui.auto_scroll
            && !self.app.ui.chat.manual_scroll
            && (self.app.ui.chat.waiting || self.app.ui.chat.follow_tail)
        {
            self.app.ui.chat.scroll = self.layout.max_scroll;
        }
        if !self.app.ui.provider_kind.supports_approvals() {
            b.badge_visible = false;
        }
        let copy_rect = self.layout.last_damage.union(self.buffer_damage[i]);
        self.buffer_damage[i] = self.layout.last_damage;
        crate::render::bgra_rect(
            canvas.data(),
            &mut pixels[i * BYTES..(i + 1) * BYTES],
            copy_rect,
        );
        if b.w != self.bounds.w || b.h != self.bounds.h {
            let region = comp.create_region(q, ());
            region.add(b.x as i32, TOP as i32, b.w as i32, b.h as i32);
            surface.set_input_region(Some(&region));
            region.destroy();
        }
        self.bounds = b;
        self.app.dirty = false;
        let hover_changed = !self.app.ui.closing()
            && self.pointer.0 >= 0.
            && self.pointer.1 >= 0.
            && self.sync_hover();
        buffers[i]
            .1
            .store(true, std::sync::atomic::Ordering::Relaxed);
        surface.attach(Some(&buffers[i].0), 0, 0);
        if !copy_rect.is_empty() {
            surface.damage_buffer(
                copy_rect.x as i32,
                copy_rect.y as i32,
                copy_rect.w as i32,
                copy_rect.h as i32,
            );
        }
        self.frame = hover_changed
            || self.app.ui.moving(now)
            || self.layout.animating(now)
            || self.layout.needs_measure(&self.app.ui)
            || (self.app.ui.chat.waiting
                && !self.app.ui.chat.answer.is_empty()
                && self.app.stream_changed);
        self.app.stream_changed = false;
        if self.frame {
            self.frame_gen = self.frame_gen.wrapping_add(1);
            surface.frame(q, self.frame_gen);
        }
        surface.commit();
        if focus.is_none()
            && !self.app.ui.closing()
            && let Some(manager) = grab_manager
        {
            self.focus_gen = self.focus_gen.wrapping_add(1);
            let g = manager.create_grab(q, self.focus_gen);
            g.add_surface(surface);
            g.commit();
            *focus = Some(g);
        }
    }

    pub(super) fn poll_timeout(
        &self,
        view_present: bool,
        ipc_pending: bool,
        waiting_empty: bool,
    ) -> Option<Timespec> {
        // A hidden output may stop issuing frame callbacks while closing.
        let timeout = if view_present && self.app.ui.closing() {
            Some(Duration::from_millis(25))
        } else {
            self.repeat
                .map(|(_, at)| at.saturating_duration_since(Instant::now()))
        };
        let thinking = waiting_empty && self.app.ui.style.speed > 0. && !self.frame;
        let now_poll = Instant::now();
        let caret_due = view_present
            .then(|| self.caret_blink_deadline(now_poll))
            .flatten()
            .map(|deadline| deadline.saturating_duration_since(now_poll));
        let timeout = if thinking {
            Some(
                timeout
                    .unwrap_or(Duration::MAX)
                    .min(Duration::from_millis(60)),
            )
        } else if waiting_empty && !self.frame {
            Some(timeout.unwrap_or(Duration::MAX).min(Duration::from_secs(1)))
        } else if self.app.discovery.is_some() {
            // Wake on timeout only as a fallback for the 20s lookup deadline.
            Some(
                timeout
                    .unwrap_or(Duration::MAX)
                    .min(Duration::from_millis(250)),
            )
        } else {
            timeout
        };
        let background_due = ipc_pending
            .then_some(Duration::from_millis(10))
            .or_else(|| {
                self.app
                    .opener
                    .has_active()
                    .then_some(Duration::from_millis(250))
            });
        let copied_due = self.app.copied_at.map(|at| {
            Duration::from_millis(1500).saturating_sub(now_poll.saturating_duration_since(at))
        });
        let timeout = [
            self.app
                .ui
                .notice
                .map(|(_, until)| until.saturating_duration_since(now_poll)),
            timeout,
            copied_due,
            background_due,
            self.app
                .job
                .as_ref()
                .and_then(crate::backend::Session::timeout),
        ]
        .into_iter()
        .flatten()
        .min();
        match (timeout, caret_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
        .and_then(|duration| Timespec::try_from(duration).ok())
    }

    pub(super) fn apply_live_settings(&mut self, mut cfg: crate::config::Config) {
        // Startup approval policy and auto-capture mode do not change a running session.
        self.app.ui.style = configured_style(&cfg);
        cfg.auto_approve_default = self.app.config.auto_approve_default;
        cfg.screen_capture = self.app.config.screen_capture;
        self.app.reload_config_with_reason(Some(cfg), None);
        if self.app.ui.quick_prompts != self.app.config.quick_prompts {
            // A saved prompt can change its capture policy between press and release.
            self.bounds.quick_rows.fill(None);
            if matches!(self.app.ui.pressed, Hit::QuickPrompt(_)) {
                self.app.ui.pressed = Hit::None;
            }
        }
        self.app.ui.quick_prompts = self.app.config.quick_prompts.clone();
        if self.app.ui.quick_prompts.is_empty() {
            self.app.ui.quick_picker_open = false;
            self.app.ui.quick_picker_idx = 0;
        } else {
            self.app.ui.quick_picker_idx = self
                .app
                .ui
                .quick_picker_idx
                .min(self.app.ui.quick_prompts.len() - 1);
        }
        self.app.dirty = true;
    }

    pub(super) fn handle_ipc(
        &mut self,
        incoming: ipc::Command,
        view_present: bool,
        capturing: bool,
    ) -> ipc::Reply {
        match incoming {
            ipc::Command::Reload => {
                let (Some(cfg), _) = crate::config::Config::load_with_reason() else {
                    return ipc::Reply::Busy;
                };
                self.apply_live_settings(cfg);
                ipc::Reply::Ok
            }
            ipc::Command::RevokeGrants => {
                self.app.revoke_grants();
                ipc::Reply::Ok
            }
            ipc::Command::CancelTask => {
                if self.app.ui.chat.waiting {
                    self.app.cancel_turn();
                }
                ipc::Reply::Ok
            }
            ipc::Command::Quit => {
                self.done = true;
                ipc::Reply::Ok
            }
            ipc::Command::Status => ipc::Reply::Running {
                visible: view_present && !self.app.ui.closing(),
                waiting: self.app.ui.chat.waiting,
                provider: self.app.config.provider.active,
                model: if self.app.config.provider.active == crate::config::ProviderKind::Agy {
                    self.app.ui.picker.active.id.clone()
                } else {
                    self.app
                        .config
                        .provider
                        .model
                        .as_deref()
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .unwrap_or("default")
                        .to_owned()
                },
                auto_approve: self.app.ui.auto_approve,
                active_grants: self.app.active_grant_count(),
            },
            ipc::Command::Toggle | ipc::Command::ToggleWithScreen | ipc::Command::ToggleRegion => {
                if capturing || self.pending_capture.is_some() {
                    if incoming == ipc::Command::Toggle {
                        self.dismiss(Instant::now());
                        return ipc::Reply::Ok;
                    }
                    return ipc::Reply::Busy;
                }
                if self.app.ui.closing() || incoming != ipc::Command::Toggle {
                    let reopening_from_hidden = !view_present || self.app.ui.closing();
                    let (cfg, reason) = crate::config::Config::load_with_reason();
                    let config_ok = cfg.is_some();
                    self.app.reload_config_with_reason(cfg, reason);
                    if self.app.ui.quick_prompts != self.app.config.quick_prompts {
                        self.bounds.quick_rows.fill(None);
                        if matches!(self.app.ui.pressed, Hit::QuickPrompt(_)) {
                            self.app.ui.pressed = Hit::None;
                        }
                    }
                    self.app.ui.quick_prompts = self.app.config.quick_prompts.clone();
                    if self.app.ui.quick_prompts.is_empty() {
                        self.app.ui.quick_picker_open = false;
                        self.app.ui.quick_picker_idx = 0;
                    } else {
                        self.app.ui.quick_picker_idx = self
                            .app
                            .ui
                            .quick_picker_idx
                            .min(self.app.ui.quick_prompts.len() - 1);
                    }
                    self.app.ui.style = configured_style(&self.app.config);
                    if reopening_from_hidden
                        && self.app.config.new_chat_on_open
                        && !self.app.ui.chat.waiting
                    {
                        self.app.reset_chat(configured_style(&self.app.config));
                        self.layout = Layout::default();
                        self.pressed_send = None;
                        self.pressed_link = None;
                        self.repeat = None;
                        if let Some(reason) = reason {
                            self.app.ui.notify(reason);
                        }
                    }
                    if self.app.config.start_expanded {
                        self.app.ui.set_expanded(Instant::now(), true);
                    }
                    self.pending_capture = capture_request(incoming, &self.app.config, config_ok);
                    if self.pending_capture.is_none() {
                        if self.app.job.is_none() {
                            self.app.warmed = false;
                        }
                        self.app.ui.reopen(Instant::now());
                    }
                } else {
                    self.dismiss(Instant::now());
                }
                self.app.dirty = true;
                ipc::Reply::Ok
            }
        }
    }
}
