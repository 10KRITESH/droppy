//! Event-loop helpers for frame submission, background polling, timeouts, and IPC.
use super::*;
use crate::worker::Worker;
use std::process::{Command, Stdio};

use crate::render::tokens::motion::{CARET_PERIOD, COPIED_HOLD};

impl State {
    // Continue a pointer drag across the clipped viewport one row at a time.
    // No timer runs at either boundary, on release or while a menu is open.
    fn selection_scroll(&self) -> Option<isize> {
        let ui = &self.app.ui;
        if !matches!(ui.pressed, Hit::Text | Hit::Link(_))
            || ui.selection.is_none()
            || ui.closing()
            || self.bounds.menu
            || self.bounds.quick_menu
            || ui.chat.approval.is_some()
        {
            return None;
        }
        let bottom = TOP + self.bounds.h - self.bounds.field_h - self.bounds.chip_h - 27.;
        if self.pointer.1 < TOP + crate::render::tokens::TRANSCRIPT_TOP
            && ui.chat.scroll > self.layout.min_scroll
        {
            Some(-1)
        } else if self.pointer.1 > bottom && ui.chat.scroll < self.layout.max_scroll {
            Some(1)
        } else {
            None
        }
    }

    fn caret_blink_deadline(&self, now: Instant) -> Option<Instant> {
        (self.app.ui.style.speed > 0.
            && !self.app.ui.closing()
            && !self.app.ui.picker.open
            && self.app.ui.selection.is_none()
            && self.app.ui.approval_focus == Hit::None
            && !self.app.ui.quick_picker_open
            && self.app.ui.draft.range().is_empty())
        .then(|| now + CARET_PERIOD.saturating_sub(now.saturating_duration_since(self.caret_timer)))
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
        use xkb::keysyms as k;
        let Some(raw_code) = key.checked_add(8) else {
            return false;
        };
        self.keyboard.as_ref().is_some_and(|s| {
            let sym = s.key_get_one_sym(xkb::Keycode::new(raw_code)).raw();
            if matches!(sym, k::KEY_Escape | k::KEY_Return | k::KEY_KP_Enter)
                || (sym == k::KEY_space
                    && (self.app.ui.keyboard_focus != Hit::None
                        || self.app.ui.approval_focus != Hit::None
                        || self.app.ui.picker.open))
            {
                return false;
            }
            !s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE)
                && !s.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE)
                && !s.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE)
                && s.get_keymap().key_repeats(xkb::Keycode::new(raw_code))
        })
    }

    pub(super) fn tick_background(&mut self, view_present: bool, now: Instant) {
        let was_exiting = self.app.ui.motion.attachment_exiting || self.app.ui.motion.quote_exiting;
        self.app.ui.motion.reap_settled(now);
        if was_exiting
            && !(self.app.ui.motion.attachment_exiting || self.app.ui.motion.quote_exiting)
        {
            self.app.dirty = true;
        }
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
        if view_present
            && now >= self.selection_scroll_at
            && let Some(step) = self.selection_scroll()
        {
            self.scroll(step);
            self.selection_scroll_at = now + Duration::from_millis(85);
        }
        let action = CopyJob::finish(&mut self.app.copy);
        self.finish_copy(action, now);
        self.app.opener.reap();
        if let Some(copied_at) = self.app.copied_at
            && now.saturating_duration_since(copied_at) >= COPIED_HOLD
        {
            self.app.copied_at = None;
            self.app.ui.copied_block = None;
            self.app.ui.copied_block_idx = None;
            self.app.dirty = true;
        }
        if view_present
            && self
                .caret_blink_deadline(now)
                .is_some_and(|deadline| now >= deadline)
        {
            self.caret_timer = now;
            self.app.ui.caret_on = !self.app.ui.caret_on;
            self.blink_pending = true;
        }
        if view_present && !self.frame && self.layout.pip_deadline().is_some_and(|at| now >= at) {
            self.app.dirty = true;
        }
        self.check_helpers();
        let waiting = self.app.ui.chat.waiting;
        let approval = self.app.ui.chat.approval.as_ref().map(|a| a.id);
        self.app.finish_browse();
        self.app.check_job();
        if view_present
            && !self.frame
            && (self.app.stream_dirty || self.layout.measure_due_at().is_some())
            && self
                .layout
                .stream_deadline(&self.app.ui)
                .is_none_or(|due| now >= due)
        {
            self.app.dirty = true;
        }
        // Only notify on transitions. Never pass model, message or tool data to the desktop.
        if let Some(text) = self.background_notice(view_present, waiting, approval) {
            if self.notification.is_none() {
                self.spawn_notification(text);
            } else {
                // Keep a finish transition from being lost behind a permission notice.
                self.pending_notice = Some(text);
            }
        } else if self.notification.is_none()
            && let Some(text) = self.pending_notice.take()
        {
            self.spawn_notification(text);
        }
        self.app.check_models();
        // Warm once per conversation. An idle failure is retried only on submission.
        if self.app.config.prewarm_session
            && view_present
            && self.app.stopping.is_none()
            && !self.app.warmed
            && !self.app.ui.closing()
            && !self.app.ui.picker.open
            && self.app.ui.approval_focus == Hit::None
            && !self.app.ui.quick_picker_open
        {
            self.app.prewarm();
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

    fn spawn_notification(&mut self, text: &'static str) {
        match Worker::spawn("droppy-notify", move || {
            let mut cmd = Command::new("notify-send");
            crate::desktop_filter_env(&mut cmd);
            cmd.args(["--app-name=droppy", "droppy", text]);
            if crate::agy::run_stdout_bounded(cmd, 1024, Duration::from_secs(3)).is_err() {
                crate::log::line("notifications: notify-send failed");
            }
        }) {
            Ok(worker) => self.notification = Some(worker),
            Err(_) => crate::log::line("notifications: worker failed to spawn"),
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
            changes,
            ..
        }) = view
        else {
            return;
        };
        if !self.configured || (!self.app.dirty && !self.blink_pending) || self.frame {
            return;
        }
        let Some(i) = buffers
            .iter()
            .position(|(_, busy)| !busy.load(std::sync::atomic::Ordering::Relaxed))
        else {
            return;
        };
        self.blink_pending = false;
        let mut b = if !self.app.dirty && self.layout.blink(canvas, self.app.ui.caret_visible()) {
            self.bounds
        } else {
            self.app.flush_stream();
            let gaze = if self.pointer_over_panel() {
                Some(self.pointer)
            } else {
                self.desktop_gaze
                    .map(|(x, y)| (x, y - self.panel_offset as f32))
            };
            self.layout.pip_pointer(gaze);
            self.layout.draw(canvas, face, &self.app.ui, now)
        };
        if self.app.ui.auto_scroll
            && !self.app.ui.chat.manual_scroll
            && (self.app.ui.chat.waiting || self.app.ui.chat.follow_tail)
        {
            self.app.ui.chat.scroll = self.layout.max_scroll;
        }
        if !self.app.ui.provider_kind.supports_approvals() {
            b.badge_visible = false;
        }
        let offset = super::view::panel_offset(configured_anchor(&self.app.config), b.h);
        let copy_rect = changes.update(pixels, i, canvas.data(), self.layout.last_damage, offset);
        if b.w != self.bounds.w || b.h != self.bounds.h || self.panel_offset != offset {
            if self.pointer.0 >= 0. {
                self.pointer.1 += self.panel_offset as f32 - offset as f32;
            }
            self.panel_offset = offset;
            let region = comp.create_region(q, ());
            region.add(
                b.x as i32,
                TOP as i32 + offset as i32,
                b.w as i32,
                b.h as i32,
            );
            surface.set_input_region(Some(&region));
            region.destroy();
        }
        self.bounds = b;
        self.app.dirty = false;
        self.extend_selection();
        let hover_changed = !self.app.ui.closing() && self.pointer.0 >= 0. && self.sync_hover();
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
        let waiting_anim = self.app.ui.chat.waiting
            && self.app.ui.expanded()
            && self.app.ui.style.speed > 0.
            && (self.app.ui.chat.answer.is_empty()
                || self
                    .app
                    .ui
                    .chat
                    .steps
                    .iter()
                    .any(|s| s.status == crate::ui::ToolStatus::Running));
        self.frame = self.app.dirty
            || hover_changed
            || waiting_anim
            || self.app.ui.moving(now)
            || self.layout.animating(now)
            || self.layout.effects_active(now)
            || (self.layout.needs_measure(&self.app.ui)
                && !self.layout.measure_blocked(&self.app.ui));
        if self.frame {
            self.frame_gen = self.frame_gen.wrapping_add(1);
            surface.frame(q, self.frame_gen);
        }
        surface.commit();
        if self.should_grab_focus(focus.is_some())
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
        let copied_due = self
            .app
            .copied_at
            .map(|at| COPIED_HOLD.saturating_sub(now_poll.saturating_duration_since(at)));
        // A dirty frame may already be waiting for a buffer release. Do not
        // turn an expired formatting deadline into a zero-timeout poll loop.
        let stream_due = (view_present
            && self.configured
            && !self.frame
            && !self.app.dirty
            && (self.app.stream_dirty || self.layout.measure_due_at().is_some()))
        .then(|| self.layout.stream_deadline(&self.app.ui))
        .flatten()
        .map(|due| due.saturating_duration_since(now_poll));
        let timeout = [
            self.app
                .ui
                .notice
                .map(|(_, until)| until.saturating_duration_since(now_poll)),
            timeout,
            copied_due,
            self.selection_scroll()
                .filter(|_| view_present)
                .map(|_| self.selection_scroll_at.saturating_duration_since(now_poll)),
            stream_due,
            (view_present && self.configured && !self.frame && !self.app.dirty)
                .then(|| self.layout.pip_deadline())
                .flatten()
                .map(|at| at.saturating_duration_since(now_poll)),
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

    pub(super) fn sync_quick_prompts(&mut self) {
        if self.app.ui.tools_menu.is_some() && self.app.ui.quick_picker_open {
            self.app
                .ui
                .quick_prompts
                .clone_from(&self.app.config.quick_prompts);
            return;
        }
        if self.app.ui.quick_prompts != self.app.config.quick_prompts {
            // A saved prompt can change its capture policy between press and release.
            self.bounds.quick_rows.fill(None);
            if matches!(self.app.ui.pressed, Hit::QuickPrompt(_)) {
                self.app.ui.pressed = Hit::None;
            }
            self.app.ui.quick_prompts = self.app.config.quick_prompts.clone();
        }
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
    }

    pub(super) fn apply_live_settings(&mut self, cfg: crate::config::Config) {
        let style = configured_style(&cfg);
        if self.app.ui.style.panel_width != style.panel_width {
            self.app.ui.clear_selection();
        }
        self.app.ui.style = style;
        self.app.reload_live_config(Some(cfg), None);
        self.sync_quick_prompts();
        self.app.dirty = true;
    }

    pub(super) fn handle_ipc(
        &mut self,
        incoming: ipc::Command,
        view_present: bool,
        capturing: bool,
    ) -> ipc::Reply {
        self.handle_ipc_with_loader(
            incoming,
            view_present,
            capturing,
            crate::config::Config::load_with_reason,
        )
    }

    pub(super) fn handle_ipc_with_loader(
        &mut self,
        incoming: ipc::Command,
        view_present: bool,
        capturing: bool,
        load_config: impl FnOnce() -> (Option<crate::config::Config>, Option<&'static str>),
    ) -> ipc::Reply {
        match incoming {
            ipc::Command::Reload => {
                let (cfg, reason) = load_config();
                let Some(cfg) = cfg else {
                    self.app.reload_live_config(None, reason);
                    self.sync_quick_prompts();
                    return ipc::Reply::Error {
                        reason: reason.unwrap_or("Invalid configuration").into(),
                    };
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
                        .pi_local
                        .as_ref()
                        .map(|p| p.model.as_str())
                        .or(self.app.config.provider.model.as_deref())
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .unwrap_or("default")
                        .to_owned()
                },
                auto_approve: self.app.ui.auto_approve,
                sandbox: self
                    .app
                    .config
                    .provider
                    .active
                    .supports_approvals()
                    .then(|| self.app.ui.sandbox()),
                active_grants: self.app.active_grant_count(),
                pi_tools: (self.app.config.provider.active == crate::config::ProviderKind::Pi)
                    .then(|| {
                        self.app
                            .ui
                            .pi_access
                            .tools()
                            .into_iter()
                            .map(String::from)
                            .collect()
                    }),
            },
            ipc::Command::Toggle | ipc::Command::ToggleWithScreen | ipc::Command::ToggleRegion => {
                if capturing || self.pending_capture.is_some() {
                    if incoming == ipc::Command::Toggle {
                        self.dismiss(Instant::now());
                        return ipc::Reply::Ok;
                    }
                    return ipc::Reply::Busy;
                }
                let hidden = !view_present || self.app.ui.closing();
                if hidden || incoming != ipc::Command::Toggle {
                    let reopening_from_hidden = hidden;
                    let (cfg, reason) = load_config();
                    let config_ok = cfg.is_some();
                    self.app.reload_live_config(cfg, reason);
                    self.sync_quick_prompts();
                    let style = configured_style(&self.app.config);
                    if reopening_from_hidden
                        && self.app.config.new_chat_on_open
                        && !self.app.ui.chat.waiting
                    {
                        self.app.reset_chat(style);
                        self.layout = Layout::default();
                        self.pressed_send = None;
                        self.pressed_link = None;
                        self.repeat = None;
                        if let Some(reason) = reason {
                            self.app.ui.notify(reason);
                        }
                    } else {
                        self.app.ui.style = style;
                    }
                    if self.app.config.start_expanded {
                        self.app.ui.set_expanded(Instant::now(), true);
                    }
                    self.pending_capture = capture_request(incoming, &self.app.config, config_ok);
                    if config_ok
                        && matches!(
                            incoming,
                            ipc::Command::ToggleWithScreen | ipc::Command::ToggleRegion
                        )
                        && !self.app.config.provider.active.supports_images()
                    {
                        self.app.ui.notify(crate::app::unsupported_image_notice(
                            self.app.config.provider.active,
                            false,
                        ));
                    }
                    if self.pending_capture.is_none() {
                        if self.app.job.is_none() {
                            self.app.warmed = false;
                        }
                        self.grab_released_while_open = false;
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
