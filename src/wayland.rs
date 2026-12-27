mod dispatch;
mod input;
mod view;
use view::View;

#[cfg(test)]
mod tests;
use crate::clipboard::{Action, CopyJob, CopyOutcome, PasteJob, PasteOutcome};
use crate::{font, ipc, render::Layout, ui::*};
use anyhow::{Context, Result};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create},
};
use std::{
    fs::File,
    io::ErrorKind,
    os::{fd::AsFd, unix::fs::FileExt},
    path::Path,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_pointer, wl_region, wl_registry,
        wl_seat, wl_shm, wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1 as cursor, wp_cursor_shape_manager_v1 as cm,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer,
};
use xkbcommon::xkb;

const BYTES: usize = (WIDTH * HEIGHT * 4) as usize;

#[derive(Default)]
struct Devices {
    manager: Option<cm::WpCursorShapeManagerV1>,
    cursor: Option<cursor::WpCursorShapeDeviceV1>,
    serial: Option<u32>,
    pointer: Option<wl_pointer::WlPointer>,
    keys: Option<wl_keyboard::WlKeyboard>,
}
use crate::focus::{
    hyprland_focus_grab_manager_v1::HyprlandFocusGrabManagerV1 as GrabManager,
    hyprland_focus_grab_v1 as grab,
};
struct State {
    app: crate::app::App,
    grab_cleared: bool,
    focus_gen: u64,
    frame_gen: u64,
    devices: Devices,
    layout: Layout,
    bounds: Bounds,
    pointer: (f32, f32),
    pressed_link: Option<(std::sync::Arc<str>, u64)>,
    scroll_accum: f64,
    caret_timer: Instant,
    capture_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_capture: Option<crate::capture::CaptureRequest>,
    keyboard: Option<xkb::State>,
    repeat: Option<(u32, Instant)>,
    repeat_delay: Duration,
    period: Option<Duration>,
    buffer_damage: [crate::render::Damage; 2],
    configured: bool,
    frame: bool,
    view_closed: bool,
    unconfigured_closes: u8,
    done: bool,
}
fn capture_request(
    command: ipc::Command,
    config: &crate::config::Config,
    config_ok: bool,
) -> Option<crate::capture::CaptureRequest> {
    use crate::capture::CaptureRequest;
    match command {
        ipc::Command::ToggleWithScreen if config_ok => Some(CaptureRequest::Full),
        ipc::Command::ToggleWithScreen => None,
        ipc::Command::ToggleRegion => Some(CaptureRequest::Region),
        ipc::Command::Toggle if config_ok => CaptureRequest::from_mode(config.screen_capture),
        _ => None,
    }
}

pub fn run(cmd: ipc::Command) -> Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("No desktop runtime directory")?;
    let mut ipc_server = match ipc::open(Path::new(&dir), cmd)? {
        ipc::OpenOutcome::Owner(server) => server,
        ipc::OpenOutcome::Forwarded(reply) => {
            if matches!(cmd, ipc::Command::Status) {
                println!("{}", serde_json::to_string(&reply)?);
            } else if matches!(reply, ipc::Reply::Busy) {
                anyhow::bail!("Dropy capture already in progress");
            }
            return Ok(());
        }
        ipc::OpenOutcome::NotRunning => {
            if matches!(cmd, ipc::Command::Status) {
                println!("{{\"status\":\"not_running\"}}");
            }
            return Ok(());
        }
    };
    let conn = Connection::connect_to_env().context("Connect to Wayland")?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let q = queue.handle();
    let comp: wl_compositor::WlCompositor = globals.bind(&q, 4..=6, ())?;
    let manager: shell::ZwlrLayerShellV1 = globals.bind(&q, 1..=5, ())?;
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=2, ())?;
    let _seat: wl_seat::WlSeat = globals.bind(&q, 5..=9, ())?;
    let grab_manager: Option<GrabManager> = globals.bind(&q, 1..=1, ()).ok();
    let mut focus: Option<grab::HyprlandFocusGrabV1> = None;

    let create_view = || View::new(&shm, &comp, &manager, &q);
    let (loaded_config, config_reason) = crate::config::Config::load_with_reason();
    let initial_config_ok = loaded_config.is_some();
    let initial_config = loaded_config.unwrap_or_default();
    let initial_capture_req = capture_request(cmd, &initial_config, initial_config_ok);
    let mut starting = initial_capture_req.is_some();
    let mut capture: Option<crate::worker::Worker<crate::capture::CaptureOutcome>> = None;
    let mut was_hidden = false;
    let mut view = initial_capture_req
        .is_none()
        .then(create_view)
        .transpose()?;
    queue.flush()?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate canvas")?;
    let mut st = State::new(Ui::new(Style::load(), Instant::now()));
    st.app.config = initial_config;
    st.app.ui.auto_approve = st.app.config.auto_approve_default;
    if let Some(reason) = config_reason {
        st.app.ui.notify(reason);
    }
    st.pending_capture = initial_capture_req;
    st.app.ui.picker = crate::models::Picker::load();
    crate::log::line("startup: wayland session initialized");
    st.devices.manager = globals.bind(&q, 1..=1, ()).ok();
    loop {
        queue.dispatch_pending(&mut st)?;
        let now = Instant::now();
        if st.app.ui.notice.is_some_and(|(_, until)| now >= until) {
            st.app.ui.notice = None;
            st.app.dirty = true;
        }
        if st.done {
            st.capture_cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(worker) = capture.take() {
                // Give an interactive selector time to release its keyboard grab.
                for _ in 0..25 {
                    if worker.is_finished() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            break;
        }
        // Ignore delayed key events from the unmapped surface during capture.
        if capture.is_some() {
            st.pending_capture = None;
        }
        if let Some(req) = st.pending_capture.take() {
            st.capture_cancel = Default::default();
            was_hidden = view.is_none();
            st.reset_view_interaction(&mut focus);
            let hidden = view.take().map(|old| {
                drop(old);
                let (sent, received) = std::sync::mpsc::channel();
                conn.display().sync(&q, sent);
                received
            });
            let cancelled = st.capture_cancel.clone();
            let config = st.app.config.clone();
            capture = Some(crate::worker::Worker::spawn("dropy-capture", move || {
                if let Some(hidden) = hidden
                    && !view::wait_hidden(hidden, &cancelled, Duration::from_secs(2))
                {
                    return crate::capture::CaptureOutcome::Failed(
                        "Overlay hide was not acknowledged".into(),
                    );
                }
                crate::capture::capture_sync(req, &config, &cancelled)
            })?);
        }
        if capture.as_ref().is_some_and(|worker| worker.is_finished()) {
            let outcome = capture.take().unwrap().join().unwrap_or_else(|_| {
                crate::capture::CaptureOutcome::Failed("Capture worker failed".into())
            });
            let initial = std::mem::take(&mut starting);
            if st.capture_cancel.load(std::sync::atomic::Ordering::Relaxed)
                || (matches!(outcome, crate::capture::CaptureOutcome::Cancelled) && was_hidden)
            {
                if initial {
                    break;
                }
                continue;
            }
            if !matches!(outcome, crate::capture::CaptureOutcome::Cancelled) {
                st.app.ui.attachment = attachment_from_capture(outcome);
                if st.app.ui.attachment.visible() {
                    st.app.ui.set_expanded(Instant::now(), true);
                }
            }
            if st.app.job.is_none() {
                st.app.warmed = false;
            }
            st.buffer_damage = [crate::render::Damage::FULL; 2];
            st.configured = false;
            st.frame = false;
            view = Some(create_view()?);
            st.app.ui.reopen(Instant::now());
            st.app.dirty = true;
            continue;
        }
        if st.view_closed {
            st.view_closed = false;
            if capture.is_some() || st.pending_capture.is_some() {
                continue;
            }
            let was_configured = st.configured;
            if view.take().is_some() {
                st.reset_view_interaction(&mut focus);
            }
            if !was_configured {
                st.unconfigured_closes = st.unconfigured_closes.saturating_add(1);
            } else {
                st.unconfigured_closes = 0;
            }
            if !st.app.ui.closing() && !st.done {
                if st.unconfigured_closes >= 3 {
                    crate::log::line(
                        "wayland: surface closed repeatedly without configure; hiding overlay",
                    );
                    st.unconfigured_closes = 0;
                    st.app.ui.close(now);
                } else if let Ok(recreated) = create_view() {
                    view = Some(recreated);
                    st.app.dirty = true;
                } else {
                    crate::log::line(
                        "wayland: failed to recreate layer surface after output removal",
                    );
                    st.app.ui.close(now);
                }
            }
        }
        if st.grab_cleared || st.app.ui.closing() {
            if let Some(g) = focus.take() {
                st.focus_gen = st.focus_gen.wrapping_add(1);
                g.destroy();
            }
            st.grab_cleared = false;
        }
        if st.app.ui.closed(now) && view.take().is_some() {
            st.reset_view_interaction(&mut focus);
            st.app.discovery = None;
            st.app.ui.refreshing = false;
        }
        if view.is_none() || st.app.ui.closing() {
            st.app.paste = None;
        } else if let Some(outcome) = PasteJob::finish(&mut st.app.paste, &st.app.ui.draft) {
            match outcome {
                PasteOutcome::Text(text) => st.app.ui.insert(now, &text),
                PasteOutcome::Oversize => st.app.ui.notify("Paste exceeds 8192-byte limit"),
                PasteOutcome::Empty => st.app.ui.notify("Clipboard has no text"),
                PasteOutcome::Failed => st.app.ui.notify("Paste failed"),
                PasteOutcome::Changed => st.app.ui.notify("Draft changed; paste discarded"),
            }
            st.app.dirty = true;
        }
        let action = CopyJob::finish(&mut st.app.copy);
        st.finish_copy(action, now);
        st.app.opener.reap();
        if let Some(copied_at) = st.app.copied_at
            && now.saturating_duration_since(copied_at) >= Duration::from_millis(1500)
        {
            st.app.copied_at = None;
            st.app.ui.copied_block = None;
            st.app.dirty = true;
        }
        if view.is_some()
            && !st.app.ui.closing()
            && !st.app.ui.picker.open
            && st.app.ui.draft.range().is_empty()
            && now.saturating_duration_since(st.caret_timer) >= Duration::from_millis(530)
        {
            st.caret_timer = now;
            st.app.ui.caret_on = !st.app.ui.caret_on;
            st.app.dirty = true;
        }
        // While text is streaming, never outpace the compositor.
        st.app.check_job();
        st.app.check_models();
        // Warm once per conversation. An idle failure is retried only on
        // submission, never in an unattended restart loop.
        if view.is_some()
            && st.app.stopping.is_none()
            && !st.app.warmed
            && !st.app.ui.closing()
            && !st.app.ui.picker.open
        {
            st.app.warmed = true;
            if st.app.ensure_session().is_err() {
                crate::log::line("agy: session warmup failed");
            }
        }
        if let Some((key, when)) = st.repeat
            && now >= when
        {
            st.press(key);
            st.repeat = st.period.map(|delay| (key, now + delay));
        }
        if let Some(View {
            surface,
            buffers,
            pixels,
            ..
        }) = &mut view
            && st.configured
            && st.app.dirty
            && !st.frame
            && let Some(i) = buffers
                .iter()
                .position(|(_, busy)| !busy.load(std::sync::atomic::Ordering::Relaxed))
        {
            st.app.flush_stream();
            let b = st.layout.draw(&mut canvas, &mut face, &st.app.ui, now);
            let copy_rect = st.layout.last_damage.union(st.buffer_damage[i]);
            st.buffer_damage[i] = st.layout.last_damage;
            crate::render::bgra_rect(
                canvas.data(),
                &mut pixels[i * BYTES..(i + 1) * BYTES],
                copy_rect,
            );
            if b.w != st.bounds.w || b.h != st.bounds.h {
                let region = comp.create_region(&q, ());
                region.add(b.x as i32, TOP as i32, b.w as i32, b.h as i32);
                surface.set_input_region(Some(&region));
                region.destroy();
            }
            st.bounds = b;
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
            st.frame = st.app.ui.moving(now)
                || st.layout.animating(now)
                || st.layout.needs_measure(&st.app.ui)
                || (st.app.ui.chat.waiting
                    && !st.app.ui.chat.answer.is_empty()
                    && st.app.stream_changed);
            st.app.stream_changed = false;
            if st.frame {
                st.frame_gen = st.frame_gen.wrapping_add(1);
                surface.frame(&q, st.frame_gen);
            }
            surface.commit();
            if focus.is_none()
                && !st.app.ui.closing()
                && let Some(manager) = &grab_manager
            {
                st.focus_gen = st.focus_gen.wrapping_add(1);
                let g = manager.create_grab(&q, st.focus_gen);
                g.add_surface(surface);
                g.commit();
                focus = Some(g);
            }
            st.app.dirty = false;
        }
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds: [PollFd<'_>; 16] = std::array::from_fn(|_| PollFd::new(&conn, PollFlags::IN));
        fds[1] = PollFd::new(&ipc_server.listener, PollFlags::IN);
        let mut nfds = 2usize;
        for ready in [
            st.app.saving.as_ref().map(|w| &w.ready),
            st.app.stopping.as_ref().map(|w| &w.ready),
            capture.as_ref().map(|w| &w.ready),
            st.app.copy.as_ref().map(|c| &c.worker.ready),
            st.app.paste.as_ref().map(|p| &p.worker.ready),
        ]
        .into_iter()
        .flatten()
        {
            fds[nfds] = PollFd::new(ready, PollFlags::IN);
            nfds += 1;
        }
        if let Some(job) = &st.app.job {
            fds[nfds] = PollFd::new(&job.output, PollFlags::IN);
            nfds += 1;
            if let Some(ref err) = job.err {
                fds[nfds] = PollFd::new(err, PollFlags::IN);
                nfds += 1;
            }
            if job.pending() {
                fds[nfds] = PollFd::new(&job.input, PollFlags::OUT);
                nfds += 1;
            }
        }
        if let Some(disc) = &st.app.discovery {
            if let Some(ref out) = disc.out {
                fds[nfds] = PollFd::new(out, PollFlags::IN);
                nfds += 1;
            }
            if let Some(ref err) = disc.err {
                fds[nfds] = PollFd::new(err, PollFlags::IN);
                nfds += 1;
            }
        }
        // A hidden output may stop issuing frame callbacks while closing.
        let timeout = if view.is_some() && st.app.ui.closing() {
            Some(Duration::from_millis(25))
        } else {
            st.repeat
                .map(|(_, at)| at.saturating_duration_since(Instant::now()))
        };
        let waiting_empty = view.is_some()
            && st.app.ui.chat.waiting
            && st.app.ui.chat.answer.is_empty()
            && st.app.ui.expanded();
        let thinking = waiting_empty && st.app.ui.style.speed > 0. && !st.frame;
        let now_poll = Instant::now();
        let caret_due = if view.is_some()
            && !st.app.ui.closing()
            && !st.app.ui.picker.open
            && st.app.ui.draft.range().is_empty()
        {
            Some(
                Duration::from_millis(530)
                    .saturating_sub(now_poll.saturating_duration_since(st.caret_timer)),
            )
        } else {
            None
        };
        let timeout = if thinking {
            Some(
                timeout
                    .unwrap_or(Duration::MAX)
                    .min(Duration::from_millis(60)),
            )
        } else if waiting_empty && !st.frame {
            Some(timeout.unwrap_or(Duration::MAX).min(Duration::from_secs(1)))
        } else if st.app.discovery.is_some() {
            // Wake on timeout only as a fallback for the 20s lookup deadline.
            Some(
                timeout
                    .unwrap_or(Duration::MAX)
                    .min(Duration::from_millis(250)),
            )
        } else {
            timeout
        };
        let background_due = ipc_server
            .pending()
            .then_some(Duration::from_millis(10))
            .or_else(|| {
                st.app
                    .opener
                    .has_active()
                    .then_some(Duration::from_millis(250))
            });
        let copied_due = st.app.copied_at.map(|at| {
            Duration::from_millis(1500).saturating_sub(now_poll.saturating_duration_since(at))
        });
        let timeout = [
            st.app
                .ui
                .notice
                .map(|(_, until)| until.saturating_duration_since(now_poll)),
            timeout,
            copied_due,
            background_due,
            st.app.job.as_ref().and_then(crate::agy::Job::timeout),
        ]
        .into_iter()
        .flatten()
        .min();
        let timeout = match (timeout, caret_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
        .and_then(|duration| Timespec::try_from(duration).ok());
        match poll(&mut fds[..nfds], timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Ok(0) => {
                if waiting_empty {
                    st.app.dirty = true;
                }
            }
            r => {
                r?;
            }
        }
        let wayland_ready = !fds[0].revents().is_empty();
        if !fds[1].revents().is_empty() || ipc_server.pending() {
            ipc_server.poll_commands(|incoming| match incoming {
                ipc::Command::Quit => {
                    st.done = true;
                    ipc::Reply::Ok
                }
                ipc::Command::Status => ipc::Reply::Running {
                    visible: view.is_some() && !st.app.ui.closing(),
                    waiting: st.app.ui.chat.waiting,
                    model: st.app.ui.picker.active.id.clone(),
                    auto_approve: st.app.ui.auto_approve,
                },
                ipc::Command::Toggle
                | ipc::Command::ToggleWithScreen
                | ipc::Command::ToggleRegion => {
                    if capture.is_some() || st.pending_capture.is_some() {
                        if incoming == ipc::Command::Toggle {
                            st.dismiss(Instant::now());
                            return ipc::Reply::Ok;
                        }
                        return ipc::Reply::Busy;
                    }
                    if st.app.ui.closing() || incoming != ipc::Command::Toggle {
                        let (cfg, reason) = crate::config::Config::load_with_reason();
                        let config_ok = cfg.is_some();
                        st.app.reload_config_with_reason(cfg, reason);
                        st.app.ui.style = Style::load();
                        st.pending_capture = capture_request(incoming, &st.app.config, config_ok);
                        if st.pending_capture.is_none() {
                            if st.app.job.is_none() {
                                st.app.warmed = false;
                            }
                            st.app.ui.reopen(Instant::now());
                        }
                    } else {
                        st.dismiss(Instant::now());
                    }
                    st.app.dirty = true;
                    ipc::Reply::Ok
                }
            });
        }
        if view.is_none()
            && capture.is_none()
            && st.pending_capture.is_none()
            && !st.app.ui.closing()
            && !st.done
        {
            view = Some(create_view()?);
        }
        if wayland_ready {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(ref e))
                    if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    if let Some(g) = focus {
        g.destroy();
    }
    st.app.stop_job_async();
    if let Some(stop) = st.app.stopping.take() {
        let _ = stop.join();
    }
    if let Some(save) = st.app.saving.take() {
        let _ = save.join();
    }
    drop(view);
    queue.flush()?;
    Ok(())
}

impl State {
    fn reset_view_interaction(&mut self, focus: &mut Option<grab::HyprlandFocusGrabV1>) {
        if let Some(g) = focus.take() {
            g.destroy();
        }
        self.buffer_damage = [crate::render::Damage::FULL; 2];
        self.configured = false;
        self.frame = false;
        self.frame_gen = self.frame_gen.wrapping_add(1);
        self.focus_gen = self.focus_gen.wrapping_add(1);
        self.repeat = None;
        self.scroll_accum = 0.;
        self.devices.serial = None;
        self.pointer = (-1., -1.);
        self.pressed_link = None;
        self.app.ui.hovered_url = None;
        self.bounds = Bounds::new(0., 0.);
    }

    pub(super) fn finish_copy(&mut self, outcome: Option<CopyOutcome>, now: Instant) {
        match outcome {
            Some(CopyOutcome::Done(Action::Cut(text, range)))
                if self.app.ui.draft.text == text && self.app.ui.draft.range() == range =>
            {
                self.app.ui.draft.insert("");
                self.app.dirty = true;
            }
            Some(CopyOutcome::Done(Action::Code(idx, code)))
                if self
                    .layout
                    .copy_targets
                    .get(idx)
                    .is_some_and(|t| t.code == code) =>
            {
                let live = self.layout.copy_targets[idx].code.clone();
                self.app.ui.copied_block = Some(live);
                self.app.copied_at = Some(now);
                self.app.dirty = true;
            }
            Some(CopyOutcome::Failed) => {
                self.app.ui.notify("Copy failed");
                self.app.dirty = true;
            }
            _ => {}
        }
    }

    fn dismiss(&mut self, now: Instant) {
        self.pending_capture = None;
        self.capture_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.app.ui.close(now);
        self.app.dirty = true;
    }

    fn new(ui: Ui) -> Self {
        Self {
            app: crate::app::App::new(ui),
            grab_cleared: false,
            focus_gen: 0,
            frame_gen: 0,
            devices: Devices::default(),
            layout: Layout::default(),
            bounds: Bounds::new(0., 0.),
            pointer: (-1., -1.),
            pressed_link: None,
            scroll_accum: 0.,
            caret_timer: Instant::now(),
            capture_cancel: Default::default(),
            pending_capture: None,
            keyboard: None,
            repeat: None,
            repeat_delay: Duration::from_millis(400),
            period: None,
            buffer_damage: [crate::render::Damage::FULL; 2],
            configured: false,
            frame: false,
            view_closed: false,
            unconfigured_closes: 0,
            done: false,
        }
    }
}

fn attachment_from_capture(outcome: crate::capture::CaptureOutcome) -> Attachment {
    match outcome {
        crate::capture::CaptureOutcome::Ready(shot) => Attachment::Ready(shot),
        crate::capture::CaptureOutcome::SkippedPrivate => Attachment::SkippedPrivate,
        crate::capture::CaptureOutcome::Cancelled => Attachment::None,
        crate::capture::CaptureOutcome::Failed(reason) => {
            crate::log::line(&format!("capture: unavailable: {reason}"));
            Attachment::Failed
        }
    }
}
