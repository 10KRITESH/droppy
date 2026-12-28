//! Event-loop helpers for frame submission, background polling, timeouts, and IPC.
use super::*;

impl State {
    fn caret_blink_deadline(&self, now: Instant) -> Option<Instant> {
        (!self.app.ui.closing() && !self.app.ui.picker.open && self.app.ui.draft.range().is_empty())
            .then(|| {
                now + Duration::from_millis(530)
                    .saturating_sub(now.saturating_duration_since(self.caret_timer))
            })
    }

    pub(super) fn tick_background(&mut self, view_present: bool, now: Instant) {
        if !view_present || self.app.ui.closing() {
            self.app.paste = None;
        } else if let Some(outcome) = PasteJob::finish(&mut self.app.paste, &self.app.ui.draft) {
            match outcome {
                PasteOutcome::Text(text) => self.app.ui.insert(now, &text),
                PasteOutcome::Oversize => self.app.ui.notify("Paste exceeds 8192-byte limit"),
                PasteOutcome::Empty => self.app.ui.notify("Clipboard has no text"),
                PasteOutcome::Failed => self.app.ui.notify("Paste failed"),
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
        self.app.check_job();
        self.app.check_models();
        // Warm once per conversation. An idle failure is retried only on submission.
        if view_present
            && self.app.stopping.is_none()
            && !self.app.warmed
            && !self.app.ui.closing()
            && !self.app.ui.picker.open
        {
            self.app.warmed = true;
            if self.app.ensure_session().is_err() {
                crate::log::line("agy: session warmup failed");
            }
        }
        if let Some((key, when)) = self.repeat
            && now >= when
        {
            self.press(key);
            self.repeat = self.period.map(|delay| (key, now + delay));
        }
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
        let b = self.layout.draw(canvas, face, &self.app.ui, now);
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
        self.frame = self.app.ui.moving(now)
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
        self.app.dirty = false;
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
            self.app.job.as_ref().and_then(crate::agy::Job::timeout),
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

    pub(super) fn handle_ipc(
        &mut self,
        incoming: ipc::Command,
        view_present: bool,
        capturing: bool,
    ) -> ipc::Reply {
        match incoming {
            ipc::Command::Quit => {
                self.done = true;
                ipc::Reply::Ok
            }
            ipc::Command::Status => ipc::Reply::Running {
                visible: view_present && !self.app.ui.closing(),
                waiting: self.app.ui.chat.waiting,
                model: self.app.ui.picker.active.id.clone(),
                auto_approve: self.app.ui.auto_approve,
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
                    let (cfg, reason) = crate::config::Config::load_with_reason();
                    let config_ok = cfg.is_some();
                    self.app.reload_config_with_reason(cfg, reason);
                    self.app.ui.style = Style::load();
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
