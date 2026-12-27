mod dispatch;
mod input;

#[cfg(test)]
mod tests;
use crate::clipboard::{Action, CopyJob, PasteJob};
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
    devices: Devices,
    layout: Layout,
    bounds: Bounds,
    pointer: (f32, f32),
    scroll_accum: f64,
    caret_timer: Instant,
    pending_capture: Option<crate::capture::CaptureRequest>,
    keyboard: Option<xkb::State>,
    repeat: Option<(u32, Instant)>,
    repeat_delay: Duration,
    period: Option<Duration>,
    busy: [bool; 2],
    buffer_damage: [crate::render::Damage; 2],
    configured: bool,
    frame: bool,
    done: bool,
}
pub fn run(cmd: ipc::Command) -> Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("No desktop runtime directory")?;
    let mut ipc_server = match ipc::open(Path::new(&dir), cmd)? {
        ipc::OpenOutcome::Owner(server) => server,
        ipc::OpenOutcome::Forwarded(reply) => {
            if matches!(cmd, ipc::Command::Status) {
                println!("{}", serde_json::to_string(&reply)?);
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

    let fd = memfd_create(
        "dropy-pixels",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    ftruncate(&fd, (2 * BYTES) as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW)?;
    // SAFETY: private, sealed, fixed-size memfd, only written here and only after the
    // compositor releases the corresponding buffer. Cannot be resized during use.
    let mut pixels = unsafe { memmap2::MmapMut::map_mut(&fd)? };
    let pool = shm.create_pool(fd.as_fd(), (2 * BYTES) as i32, &q, ());
    let make_buffers = || -> [wl_buffer::WlBuffer; 2] {
        std::array::from_fn(|i| {
            pool.create_buffer(
                (i * BYTES) as i32,
                WIDTH as i32,
                HEIGHT as i32,
                (WIDTH * 4) as i32,
                wl_shm::Format::Argb8888,
                &q,
                i,
            )
        })
    };
    let create_view = || {
        let surface = comp.create_surface(&q, ());
        let panel = manager.get_layer_surface(
            &surface,
            None,
            shell::Layer::Overlay,
            "dropy".into(),
            &q,
            (),
        );
        panel.set_anchor(layer::Anchor::Top);
        panel.set_exclusive_zone(-1);
        panel.set_keyboard_interactivity(layer::KeyboardInteractivity::Exclusive);
        panel.set_size(WIDTH, HEIGHT);
        surface.commit();
        let buffers = make_buffers();
        (surface, panel, buffers)
    };
    let initial_config = crate::config::Config::load();
    let initial_capture_req = match cmd {
        ipc::Command::ToggleWithScreen => Some(crate::capture::CaptureRequest::Full),
        ipc::Command::ToggleRegion => Some(crate::capture::CaptureRequest::Region),
        _ => crate::capture::CaptureRequest::from_mode(initial_config.screen_capture),
    };
    let mut starting = initial_capture_req.is_some();
    let mut capture: Option<crate::worker::Worker<crate::capture::CaptureOutcome>> = None;
    let mut was_hidden = false;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut view = initial_capture_req.is_none().then(create_view);
    queue.flush()?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate canvas")?;
    let mut st = State::new(Ui::new(Style::load(), Instant::now()));
    st.app.config = initial_config;
    st.app.ui.auto_approve = st.app.config.auto_approve_default;
    st.pending_capture = initial_capture_req;
    st.app.ui.picker = crate::models::Picker::load();
    crate::log::line("startup: wayland session initialized");
    st.devices.manager = globals.bind(&q, 1..=1, ()).ok();
    loop {
        queue.dispatch_pending(&mut st)?;
        let now = Instant::now();
        if st.done {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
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
        if let Some(req) = st.pending_capture.take() {
            was_hidden = view.is_none();
            st.repeat = None;
            st.scroll_accum = 0.;
            st.devices.serial = None;
            st.pointer = (-1., -1.);
            st.bounds = Bounds::new(0., 0.);
            if let Some(g) = focus.take() {
                g.destroy();
            }
            if let Some((surface, panel, buffers)) = view.take() {
                for buf in buffers {
                    buf.destroy();
                }
                panel.destroy();
                surface.destroy();
            }
            if !was_hidden {
                queue.roundtrip(&mut st)?;
            }
            cancel.store(false, std::sync::atomic::Ordering::Relaxed);
            let cancelled = cancel.clone();
            let config = st.app.config.clone();
            capture = Some(crate::worker::Worker::spawn("dropy-capture", move || {
                crate::capture::capture_sync(req, &config, &cancelled)
            })?);
        }
        if capture.as_ref().is_some_and(|worker| worker.is_finished()) {
            let outcome = capture.take().unwrap().join().unwrap_or_else(|_| {
                crate::capture::CaptureOutcome::Failed("Capture worker failed".into())
            });
            let initial = std::mem::take(&mut starting);
            if cancel.load(std::sync::atomic::Ordering::Relaxed)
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
            st.busy = [false; 2];
            st.buffer_damage = [crate::render::Damage::FULL; 2];
            st.configured = false;
            st.frame = false;
            view = Some(create_view());
            st.app.ui.reopen(Instant::now());
            st.app.dirty = true;
            continue;
        }
        if st.grab_cleared || st.app.ui.closing() {
            if let Some(g) = focus.take() {
                g.destroy();
            }
            st.grab_cleared = false;
        }
        if st.app.ui.closed(now)
            && let Some((surface, panel, buffers)) = view.take()
        {
            if let Some(g) = focus.take() {
                g.destroy();
            }
            for buf in buffers {
                buf.destroy();
            }
            panel.destroy();
            surface.destroy();
            st.busy = [false; 2];
            st.buffer_damage = [crate::render::Damage::FULL; 2];
            st.configured = false;
            st.frame = false;
            st.repeat = None;
            st.scroll_accum = 0.;
            st.devices.serial = None;
            st.pointer = (-1., -1.);
            st.bounds = Bounds::new(0., 0.);
            st.app.discovery = None;
            st.app.ui.refreshing = false;
        }
        if view.is_none() || st.app.ui.closing() {
            st.app.paste = None;
        } else if let Some(text) = PasteJob::finish(&mut st.app.paste, &st.app.ui.draft) {
            st.app.ui.insert(now, &text);
            st.app.dirty = true;
        }
        let action = CopyJob::finish(&mut st.app.copy);
        st.finish_copy(action, now);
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
        if view.is_some() && !st.app.warmed && !st.app.ui.closing() && !st.app.ui.picker.open {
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
        if let Some((surface, _, buffers)) = &view
            && st.configured
            && st.app.dirty
            && !st.frame
            && let Some(i) = st.busy.iter().position(|b| !*b)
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
            st.busy[i] = true;
            surface.attach(Some(&buffers[i]), 0, 0);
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
                surface.frame(&q, ());
            }
            surface.commit();
            if focus.is_none()
                && !st.app.ui.closing()
                && let Some(manager) = &grab_manager
            {
                let g = manager.create_grab(&q, ());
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
        let mut fds: [PollFd<'_>; 10] = std::array::from_fn(|_| PollFd::new(&conn, PollFlags::IN));
        fds[1] = PollFd::new(&ipc_server.listener, PollFlags::IN);
        let mut nfds = 2usize;
        for ready in [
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
        let background_due = ipc_server.pending().then_some(Duration::from_millis(10));
        let copied_due = st.app.copied_at.map(|at| {
            Duration::from_millis(1500).saturating_sub(now_poll.saturating_duration_since(at))
        });
        let timeout = [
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
                    if capture.is_some() {
                        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        st.app.ui.close(Instant::now());
                        return ipc::Reply::Ok;
                    }
                    if st.app.ui.closing() {
                        if view.is_none() || incoming != ipc::Command::Toggle {
                            st.app.ui.style = Style::load();
                            st.app.config = crate::config::Config::load();
                            let cap_req = match incoming {
                                ipc::Command::ToggleWithScreen => {
                                    Some(crate::capture::CaptureRequest::Full)
                                }
                                ipc::Command::ToggleRegion => {
                                    Some(crate::capture::CaptureRequest::Region)
                                }
                                _ => crate::capture::CaptureRequest::from_mode(
                                    st.app.config.screen_capture,
                                ),
                            };
                            if let Some(req) = cap_req {
                                // Queue capture outside poll_commands so the IPC client
                                // gets its Reply::Ok immediately instead of timing out.
                                st.pending_capture = Some(req);
                                return ipc::Reply::Ok;
                            }
                            if st.app.job.is_none() {
                                st.app.warmed = false;
                            }
                            st.configured = false;
                            st.busy = [false; 2];
                            view = Some(create_view());
                        }
                        st.app.ui.reopen(Instant::now());
                    } else {
                        st.pending_capture = None;
                        st.app.ui.close(Instant::now());
                    }
                    st.app.dirty = true;
                    ipc::Reply::Ok
                }
            });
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
    if let Some((surface, panel, buffers)) = view {
        for buf in buffers {
            buf.destroy();
        }
        panel.destroy();
        surface.destroy();
    }
    pool.destroy();
    queue.flush()?;
    Ok(())
}

impl State {
    pub(super) fn finish_copy(&mut self, action: Option<Action>, now: Instant) {
        match action {
            Some(Action::Cut(text, range))
                if self.app.ui.draft.text == text && self.app.ui.draft.range() == range =>
            {
                self.app.ui.draft.insert("");
                self.app.dirty = true;
            }
            Some(Action::Code(idx, code))
                if self
                    .layout
                    .copy_targets
                    .get(idx)
                    .is_some_and(|t| t.code == code) =>
            {
                self.app.ui.copied_block = Some(code);
                self.app.copied_at = Some(now);
                self.app.dirty = true;
            }
            _ => {}
        }
    }

    fn new(ui: Ui) -> Self {
        Self {
            app: crate::app::App::new(ui),
            grab_cleared: false,
            devices: Devices::default(),
            layout: Layout::default(),
            bounds: Bounds::new(0., 0.),
            pointer: (-1., -1.),
            scroll_accum: 0.,
            caret_timer: Instant::now(),
            pending_capture: None,
            keyboard: None,
            repeat: None,
            repeat_delay: Duration::from_millis(400),
            period: None,
            busy: [false; 2],
            buffer_damage: [crate::render::Damage::FULL; 2],
            configured: false,
            frame: false,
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
