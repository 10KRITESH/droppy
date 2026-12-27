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
    config: crate::config::Config,
    discovery: Option<crate::models::Discovery>,
    warmed: bool,
    context: crate::context::Context,
    stream: String,
    stream_changed: bool,
    stream_dirty: bool,
    grab_cleared: bool,
    job: Option<crate::agy::Job>,
    conversation: Option<String>,
    devices: Devices,
    ui: Ui,
    layout: Layout,
    bounds: Bounds,
    pointer: (f32, f32),
    scroll_accum: f64,
    caret_timer: Instant,
    copied_at: Option<Instant>,
    pending_capture: Option<crate::capture::CaptureRequest>,
    keyboard: Option<xkb::State>,
    repeat: Option<(u32, Instant)>,
    repeat_delay: Duration,
    period: Option<Duration>,
    busy: [bool; 2],
    buffer_damage: [crate::render::Damage; 2],
    configured: bool,
    frame: bool,
    dirty: bool,
    done: bool,
}
pub fn run(cmd: ipc::Command) -> Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("No desktop runtime directory")?;
    let ipc_server = match ipc::open(Path::new(&dir), cmd)? {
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
    let initial_attachment = match initial_capture_req {
        Some(req) => match crate::capture::capture_sync(req, &initial_config) {
            crate::capture::CaptureOutcome::Cancelled => return Ok(()),
            other => attachment_from_capture(other),
        },
        None => Attachment::None,
    };

    let mut view = Some(create_view());
    queue.flush()?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate canvas")?;
    let mut st = State::new(Ui::new(Style::load(), Instant::now()));
    st.config = initial_config;
    st.ui.auto_approve = st.config.auto_approve_default;
    st.ui.attachment = initial_attachment;
    if st.ui.attachment.visible() {
        st.ui.set_expanded(Instant::now(), true);
    }
    st.ui.picker = crate::models::Picker::load();
    crate::log::line("startup: wayland session initialized");
    st.devices.manager = globals.bind(&q, 1..=1, ()).ok();
    loop {
        queue.dispatch_pending(&mut st)?;
        let now = Instant::now();
        if st.done {
            break;
        }
        if let Some(req) = st.pending_capture.take() {
            let was_hidden = view.is_none();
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
            let _ = queue.flush();
            let outcome = crate::capture::capture_sync(req, &st.config);
            if matches!(outcome, crate::capture::CaptureOutcome::Cancelled) && was_hidden {
                continue;
            }
            if !matches!(outcome, crate::capture::CaptureOutcome::Cancelled) {
                st.ui.attachment = attachment_from_capture(outcome);
                if st.ui.attachment.visible() {
                    st.ui.set_expanded(Instant::now(), true);
                }
            }
            if st.job.is_none() {
                st.warmed = false;
            }
            st.busy = [false; 2];
            st.buffer_damage = [crate::render::Damage::FULL; 2];
            st.configured = false;
            st.frame = false;
            view = Some(create_view());
            st.ui.reopen(Instant::now());
            st.dirty = true;
            continue;
        }
        if st.grab_cleared || st.ui.closing() {
            if let Some(g) = focus.take() {
                g.destroy();
            }
            st.grab_cleared = false;
        }
        if st.ui.closed(now)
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
            st.devices.serial = None;
            st.pointer = (-1., -1.);
            st.bounds = Bounds::new(0., 0.);
            st.discovery = None;
            st.ui.refreshing = false;
        }
        // While text is streaming, never outpace the compositor.
        st.check_job();
        st.check_models();
        // Warm once per conversation. An idle failure is retried only on
        // submission, never in an unattended restart loop.
        if !st.warmed && !st.ui.closing() && !st.ui.picker.open {
            st.warmed = true;
            let _ = st.ensure_session();
        }
        if let Some((key, when)) = st.repeat
            && now >= when
        {
            st.press(key);
            st.repeat = st.period.map(|delay| (key, now + delay));
        }
        if let Some((surface, _, buffers)) = &view
            && st.configured
            && st.dirty
            && !st.frame
            && let Some(i) = st.busy.iter().position(|b| !*b)
        {
            st.flush_stream();
            let b = st.layout.draw(&mut canvas, &mut face, &st.ui, now);
            let copy_rect = st.layout.last_damage.union(st.buffer_damage[i]);
            st.buffer_damage[i] = st.layout.last_damage;
            crate::bgra_rect(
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
            st.frame = st.ui.moving(now)
                || st.layout.animating(now)
                || (st.ui.chat.waiting && !st.ui.chat.answer.is_empty() && st.stream_changed);
            st.stream_changed = false;
            if st.frame {
                surface.frame(&q, ());
            }
            surface.commit();
            if focus.is_none()
                && !st.ui.closing()
                && let Some(manager) = &grab_manager
            {
                let g = manager.create_grab(&q, ());
                g.add_surface(surface);
                g.commit();
                focus = Some(g);
            }
            st.dirty = false;
        }
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let mut fds: [PollFd<'_>; 7] = std::array::from_fn(|_| PollFd::new(&conn, PollFlags::IN));
        fds[1] = PollFd::new(&ipc_server.listener, PollFlags::IN);
        let mut nfds = 2usize;
        if let Some(job) = &st.job {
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
        if let Some(disc) = &st.discovery {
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
        let timeout = if view.is_some() && st.ui.closing() {
            Some(Duration::from_millis(25))
        } else {
            st.repeat
                .map(|(_, at)| at.saturating_duration_since(Instant::now()))
        };
        let waiting_empty = view.is_some()
            && st.ui.chat.waiting
            && st.ui.chat.answer.is_empty()
            && st.ui.expanded();
        let thinking = waiting_empty && st.ui.style.speed > 0. && !st.frame;
        let now_poll = Instant::now();
        if let Some(copied_at) = st.copied_at
            && now_poll.saturating_duration_since(copied_at) >= Duration::from_millis(1500)
        {
            st.copied_at = None;
            st.ui.copied_block = None;
            st.dirty = true;
        }
        if view.is_some()
            && !st.ui.closing()
            && !st.ui.picker.open
            && st.ui.draft.range().is_empty()
            && now_poll.saturating_duration_since(st.caret_timer) >= Duration::from_millis(530)
        {
            st.caret_timer = now_poll;
            st.ui.caret_on = !st.ui.caret_on;
            st.dirty = true;
        }
        let caret_due = if view.is_some()
            && !st.ui.closing()
            && !st.ui.picker.open
            && st.ui.draft.range().is_empty()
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
        } else if st.discovery.is_some() {
            // Wake on timeout only as a fallback for the 20s lookup deadline.
            Some(
                timeout
                    .unwrap_or(Duration::MAX)
                    .min(Duration::from_millis(250)),
            )
        } else {
            timeout
        };
        let timeout = match (timeout, caret_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
        .and_then(|duration| Timespec::try_from(duration).ok());
        match poll(&mut fds[..nfds], timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Ok(0) => {
                if waiting_empty {
                    st.dirty = true;
                }
            }
            r => {
                r?;
            }
        }
        if !fds[1].revents().is_empty() {
            ipc_server.poll_commands(|incoming| match incoming {
                ipc::Command::Quit => {
                    st.done = true;
                    ipc::Reply::Ok
                }
                ipc::Command::Status => ipc::Reply::Running {
                    visible: !st.ui.closing(),
                    waiting: st.ui.chat.waiting,
                    model: st.ui.picker.active.id.clone(),
                    auto_approve: st.ui.auto_approve,
                },
                ipc::Command::Toggle
                | ipc::Command::ToggleWithScreen
                | ipc::Command::ToggleRegion => {
                    if st.ui.closing() {
                        if view.is_none() {
                            st.ui.style = Style::load();
                            st.config = crate::config::Config::load();
                            let cap_req = match incoming {
                                ipc::Command::ToggleWithScreen => {
                                    Some(crate::capture::CaptureRequest::Full)
                                }
                                ipc::Command::ToggleRegion => {
                                    Some(crate::capture::CaptureRequest::Region)
                                }
                                _ => crate::capture::CaptureRequest::from_mode(
                                    st.config.screen_capture,
                                ),
                            };
                            if let Some(req) = cap_req {
                                // Queue capture outside poll_commands so the IPC client
                                // gets its Reply::Ok immediately instead of timing out.
                                st.pending_capture = Some(req);
                                return ipc::Reply::Ok;
                            }
                            if st.job.is_none() {
                                st.warmed = false;
                            }
                            st.configured = false;
                            st.busy = [false; 2];
                            view = Some(create_view());
                        }
                        st.ui.reopen(Instant::now());
                    } else {
                        st.pending_capture = None;
                        st.ui.close(Instant::now());
                    }
                    st.dirty = true;
                    ipc::Reply::Ok
                }
            });
        }
        if !fds[0].revents().is_empty() {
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
    fn new(ui: Ui) -> Self {
        Self {
            config: crate::config::Config::default(),
            job: None,
            discovery: None,
            warmed: false,
            context: Default::default(),
            stream: String::new(),
            stream_changed: false,
            stream_dirty: false,
            grab_cleared: false,
            conversation: None,
            devices: Devices::default(),
            ui,
            layout: Layout::default(),
            bounds: Bounds::new(0., 0.),
            pointer: (-1., -1.),
            scroll_accum: 0.,
            caret_timer: Instant::now(),
            copied_at: None,
            pending_capture: None,
            keyboard: None,
            repeat: None,
            repeat_delay: Duration::from_millis(400),
            period: None,
            busy: [false; 2],
            buffer_damage: [crate::render::Damage::FULL; 2],
            configured: false,
            frame: false,
            dirty: true,
            done: false,
        }
    }

    fn flush_stream(&mut self) {
        if !self.stream_dirty || !self.ui.chat.waiting {
            return;
        }
        self.stream_dirty = false;
        let visible = self.context.visible(&self.stream);
        sanitize_into(&mut self.ui.chat.answer, visible, MAX_ANSWER_CHARS);
        self.ui.revision += 1;
    }

    fn stop_job_async(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.stop_async();
        }
    }

    fn ensure_session(&mut self) -> Result<()> {
        if self.job.is_none() {
            self.job = Some(crate::agy::Job::start(
                &self.ui.picker.active.id,
                self.conversation.as_deref(),
                self.ui.auto_approve,
            )?);
        }
        Ok(())
    }
    fn submit(&mut self, now: Instant) {
        if self.ui.chat.waiting || self.ui.draft.text.trim().is_empty() || self.ui.closing() {
            return;
        }
        let shot = self.ui.attachment.take_ready();
        if matches!(
            self.ui.attachment,
            Attachment::SkippedPrivate | Attachment::Failed
        ) {
            self.ui.attachment = Attachment::None;
        }
        self.stream.clear();
        self.stream_dirty = false;
        self.stream_changed = false;
        self.ui.submitted(now);
        self.dirty = true;
        let result = self.ensure_session().and_then(|()| {
            let job = self.job.as_mut().context("AGY session unavailable")?;
            let base_prompt = self.context.prompt(&self.ui.chat.question);
            if let Some(shot) = shot {
                let prompt = if let Some(ref win) = shot.window_label {
                    format!("[Active window: {win}]\n{base_prompt}")
                } else {
                    base_prompt
                };
                job.send_with_image(&prompt, &shot.jpeg_b64)
            } else {
                job.send(&base_prompt)
            }
        });
        if let Err(e) = result {
            self.job = None;
            self.ui.answered(format!("{e:#}"), true)
        }
    }
    fn check_job(&mut self) {
        use crate::agy::Event;
        let Some(job) = self.job.as_mut() else { return };
        let events = job
            .read()
            .unwrap_or_else(|e| vec![Event::End(format!("{e:#}"))]);
        for ev in events {
            match ev {
                Event::Conversation(id) => self.conversation = Some(id),
                Event::Delta(text) if self.ui.chat.waiting => {
                    self.stream_changed = true;
                    let remaining = 256_000usize.saturating_sub(self.stream.len());
                    if remaining > 0 {
                        self.stream
                            .push_str(&text[..text.floor_char_boundary(remaining.min(text.len()))]);
                        self.stream_dirty = true;
                    }
                    self.dirty = true;
                }
                Event::Tool if self.ui.chat.waiting => {
                    self.ui.tool = true;
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::Done(mut text) if self.ui.chat.waiting => {
                    if text.trim().is_empty() {
                        text = std::mem::take(&mut self.stream)
                    }
                    if text.trim().is_empty() {
                        text = "Completed without a text reply.".into()
                    }
                    let answer = self.context.complete(&self.ui.chat.question, &text);
                    self.stream.clear();
                    self.stream_dirty = false;
                    self.ui.answered(answer, false);
                    self.ui.carried = self.context.fresh();
                    if self.context.fresh() {
                        self.conversation = None;
                        self.job = None;
                        self.warmed = false;
                        self.dirty = true;
                        break;
                    }
                    self.dirty = true;
                }
                Event::Failed(reason) | Event::End(reason) => {
                    crate::log::line(&format!("agy: session ended: {reason}"));
                    self.job = None;
                    self.stream_dirty = false;
                    if self.ui.chat.waiting {
                        self.ui.answered(reason, true);
                        self.dirty = true
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    fn open_picker(&mut self) {
        if self.ui.chat.waiting {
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
    fn discover(&mut self) {
        self.discovery = crate::models::Discovery::start().ok();
        self.ui.refreshing = self.discovery.is_some();
        self.ui.picker.failed = self.discovery.is_none();
        self.dirty = true;
    }
    fn check_models(&mut self) {
        if let Some(model_job) = &mut self.discovery {
            match model_job.check() {
                Ok(None) => return,
                Ok(Some(groups)) => {
                    self.ui.picker.groups = groups;
                    self.ui.picker.failed = false;
                    self.ui.picker.align();
                }
                Err(_) => self.ui.picker.failed = true,
            }
            self.discovery = None;
            self.ui.refreshing = false;
            self.dirty = true
        }
    }
    fn choose(&mut self, i: usize) {
        if self.ui.picker.commit(i) {
            self.stop_job_async(); // next launch resumes Dropy's conversation ID
            self.warmed = false;
        }
        self.dirty = true;
    }
    fn scroll(&mut self, delta: isize) {
        if self.ui.picker.open {
            self.ui.picker.right = false;
            self.ui.picker.step(delta.signum());
            self.dirty = true;
            return;
        }
        let c = &mut self.ui.chat;
        let next = c
            .scroll
            .saturating_add(delta)
            .clamp(self.layout.min_scroll, self.layout.max_scroll);
        if c.scroll != next {
            c.scroll = next;
            self.dirty = true
        }
    }
    fn press(&mut self, key: u32) {
        use xkb::keysyms as k;
        let Some(state) = self.keyboard.as_ref() else {
            return;
        };
        let Some(raw_code) = key.checked_add(8) else {
            return;
        };
        let code = xkb::Keycode::new(raw_code);
        let sym = state.key_get_one_sym(code).raw();
        let active = |name: &str| state.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
        let shift = active(xkb::MOD_NAME_SHIFT);
        let now = Instant::now();
        self.dirty = true;
        self.ui.caret_on = true;
        self.caret_timer = now;
        if self.ui.closing() {
            return;
        }
        let ctrl = active(xkb::MOD_NAME_CTRL);
        if ctrl && matches!(sym, k::KEY_q | k::KEY_Q) {
            self.done = true;
            return;
        }
        if ctrl && matches!(sym, k::KEY_n | k::KEY_N) {
            let style = Style::load();
            self.ui.reset_chat(style);
            self.layout = Layout::default();
            self.conversation = None;
            self.context = Default::default();
            self.stream.clear();
            self.stream_changed = false;
            self.stream_dirty = false;
            self.stop_job_async();
            self.discovery = None;
            self.copied_at = None;
            self.warmed = false;
            self.repeat = None;
            return;
        }
        if ctrl && matches!(sym, k::KEY_m | k::KEY_M) {
            if self.ui.picker.open {
                self.ui.picker.open = false
            } else {
                self.open_picker()
            }
            return;
        }
        if self.ui.picker.open && !active(xkb::MOD_NAME_LOGO) {
            let p = &mut self.ui.picker;
            match sym {
                k::KEY_Escape => p.open = false,
                k::KEY_Left => p.right = false,
                k::KEY_Right => {
                    if p.groups.get(p.family).is_some_and(|g| g.len() > 1) {
                        p.right = true;
                    }
                }
                k::KEY_Tab => {
                    if p.groups.get(p.family).is_some_and(|g| g.len() > 1) {
                        p.right = !p.right;
                    }
                }
                k::KEY_Up => p.step(-1),
                k::KEY_Down => p.step(1),
                k::KEY_Return | k::KEY_KP_Enter | k::KEY_space => {
                    let level = p.level;
                    self.choose(level);
                }
                _ => {}
            }
            return;
        }
        let d = &mut self.ui.draft;
        if sym == k::KEY_Escape
            || (active(xkb::MOD_NAME_LOGO) && matches!(sym, k::KEY_i | k::KEY_I))
        {
            if sym == k::KEY_Escape && self.ui.chat.waiting {
                self.stop_job_async();
                self.ui.answered("Stopped by you.".into(), true);
            }
            self.ui.close(now);
        } else if ctrl {
            match sym {
                k::KEY_a | k::KEY_A => {
                    d.anchor = 0;
                    d.cursor = d.text.len();
                }
                k::KEY_c | k::KEY_C if shift => {
                    if !self.ui.chat.answer.is_empty() && !self.ui.chat.error {
                        crate::clipboard::copy_text(&self.ui.chat.answer);
                    }
                }
                k::KEY_c | k::KEY_C => {
                    let sel = d.selected();
                    if !sel.is_empty() {
                        crate::clipboard::copy_text(sel);
                    } else if !self.ui.chat.answer.is_empty() && !self.ui.chat.error {
                        crate::clipboard::copy_text(&self.ui.chat.answer);
                    }
                }
                k::KEY_s | k::KEY_S if shift => {
                    self.pending_capture = Some(crate::capture::CaptureRequest::Full);
                }
                k::KEY_r | k::KEY_R if shift => {
                    self.pending_capture = Some(crate::capture::CaptureRequest::Region);
                }
                k::KEY_x | k::KEY_X if shift => {
                    self.ui.attachment = Attachment::None;
                }
                k::KEY_x | k::KEY_X => {
                    let sel = d.selected().to_owned();
                    if !sel.is_empty() && crate::clipboard::copy_text(&sel) {
                        d.insert("");
                    }
                }
                k::KEY_v | k::KEY_V => {
                    if let Some(pasted) = crate::clipboard::paste_text() {
                        self.ui.insert(now, &pasted);
                    }
                }
                k::KEY_z | k::KEY_Z if shift => {
                    d.redo();
                }
                k::KEY_z | k::KEY_Z => {
                    d.undo();
                }
                k::KEY_Left => d.step_word(false, shift),
                k::KEY_Right => d.step_word(true, shift),
                k::KEY_BackSpace | k::KEY_w | k::KEY_W => d.erase_word(false),
                k::KEY_Delete => d.erase_word(true),
                _ => {}
            }
        } else if !active(xkb::MOD_NAME_ALT) && !active(xkb::MOD_NAME_LOGO) {
            match sym {
                k::KEY_Return | k::KEY_KP_Enter if shift => self.ui.insert(now, "\n"),
                k::KEY_Return | k::KEY_KP_Enter => {
                    if self.ui.retry() {
                        self.ui.draft.insert(&self.ui.chat.question);
                    }
                    self.submit(now);
                }
                k::KEY_Page_Up => self.scroll(-7),
                k::KEY_Page_Down => self.scroll(7),
                k::KEY_Left => d.step(false, shift),
                k::KEY_Right => d.step(true, shift),
                k::KEY_Up | k::KEY_Down => d.move_to(
                    self.layout
                        .vertical(d.cursor, if sym == k::KEY_Up { -1. } else { 1. }),
                    shift,
                ),
                k::KEY_Home => d.move_to(0, shift),
                k::KEY_End => d.move_to(d.text.len(), shift),
                k::KEY_BackSpace if d.text.is_empty() && self.ui.attachment.visible() => {
                    self.ui.attachment = Attachment::None;
                }
                k::KEY_BackSpace => d.erase(false),
                k::KEY_Delete => d.erase(true),
                _ => {
                    let text = state.key_get_utf8(code);
                    if !text.is_empty() && !text.chars().any(char::is_control) {
                        self.ui.insert(now, &text)
                    }
                }
            }
        }
    }
    fn hit_at(&self, x: f32, y: f32) -> Hit {
        if !self.bounds.menu {
            for (i, t) in self.layout.copy_targets.iter().enumerate() {
                if x >= t.x && x <= t.x + t.w && y >= t.y && y <= t.y + t.h {
                    return Hit::CopyCode(i);
                }
            }
            for (i, l) in self.layout.link_targets.iter().enumerate() {
                if x >= l.x && x <= l.x + l.w && y >= l.y && y <= l.y + l.h {
                    return Hit::Link(i);
                }
            }
        }
        self.bounds.hit(x, y)
    }
    fn motion(&mut self, x: f64, y: f64) {
        self.pointer = (x as f32, y as f32);
        let hit = self.hit_at(x as f32, y as f32);
        if self.ui.hover != hit {
            self.ui.hover = hit;
            self.dirty = true;
            if let (Some(cursor), Some(serial)) = (&self.devices.cursor, self.devices.serial) {
                cursor.set_shape(
                    serial,
                    match hit {
                        Hit::Draft => cursor::Shape::Text,
                        Hit::Model
                        | Hit::AutoApprove
                        | Hit::ClearAttachment
                        | Hit::Family(_)
                        | Hit::Level(_)
                        | Hit::Refresh
                        | Hit::Expand
                        | Hit::Close
                        | Hit::Send
                        | Hit::CopyCode(_)
                        | Hit::Link(_)
                        | Hit::Details => cursor::Shape::Pointer,
                        Hit::Transcript => cursor::Shape::Default,
                        Hit::None => cursor::Shape::Default,
                    },
                );
            }
        }
        if self.ui.pressed == Hit::Draft {
            let at = self.layout.nearest(self.pointer.0, self.pointer.1);
            if self.ui.draft.cursor != at {
                self.ui.draft.move_to(at, true);
                self.dirty = true;
            }
        }
    }
    fn click(&mut self, down: bool) {
        let hit = self.hit_at(self.pointer.0, self.pointer.1);
        let now = Instant::now();
        self.ui.caret_on = true;
        self.caret_timer = now;
        if down {
            self.ui.pressed = hit;
            if hit == Hit::Draft {
                if !self.ui.expanded() {
                    self.ui.set_expanded(now, true);
                }
                let pos = self.layout.nearest(self.pointer.0, self.pointer.1);
                self.ui.draft.move_to(pos, false)
            }
        } else {
            if hit == self.ui.pressed {
                match hit {
                    Hit::Expand => {
                        self.ui.picker.open = false;
                        self.ui.set_expanded(now, !self.ui.expanded());
                    }
                    Hit::AutoApprove if !self.ui.chat.waiting => {
                        self.ui.auto_approve = !self.ui.auto_approve;
                        self.stop_job_async();
                        self.warmed = false;
                    }
                    Hit::ClearAttachment => {
                        self.ui.attachment = Attachment::None;
                    }
                    Hit::CopyCode(idx) => {
                        if let Some(target) = self.layout.copy_targets.get(idx)
                            && crate::clipboard::copy_text(&target.code)
                        {
                            self.ui.copied_block = Some(idx);
                            self.copied_at = Some(now);
                        }
                    }
                    Hit::Link(idx) => {
                        if let Some(target) = self.layout.link_targets.get(idx) {
                            crate::clipboard::open_url(&target.url);
                        }
                    }
                    Hit::Model => {
                        if self.ui.picker.open {
                            self.ui.picker.open = false
                        } else {
                            self.open_picker()
                        }
                    }
                    Hit::Refresh => self.discover(),
                    Hit::Family(row) => {
                        let p = &mut self.ui.picker;
                        let index = p.first + row;
                        if index < p.groups.len() {
                            p.select(index);
                            p.right = true;
                            if p.groups[index].len() == 1 {
                                self.choose(0)
                            }
                        }
                    }
                    Hit::Level(i) => self.choose(i),
                    Hit::Close => self.done = true,
                    Hit::Details => self.ui.toggle_details(),
                    Hit::Send if self.ui.chat.waiting => {
                        self.stop_job_async();
                        self.ui.answered("Stopped by you.".into(), true);
                    }
                    Hit::Send => {
                        if self.ui.retry() {
                            self.ui.draft.insert(&self.ui.chat.question);
                        }
                        self.submit(now);
                    }
                    _ => {}
                }
            }
            self.ui.pressed = Hit::None;
        }
        self.dirty = true;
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

fn read_keymap(file: File, size: u32) -> Option<xkb::State> {
    if !(2..16 * 1024 * 1024).contains(&size) {
        return None;
    }
    let mut bytes = vec![0; size as usize - 1];
    file.read_exact_at(&mut bytes, 0).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let map = xkb::Keymap::new_from_string(
        &ctx,
        String::from_utf8(bytes).ok()?,
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    Some(xkb::State::new(&map))
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        ev: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_keyboard::Event::*;
        match ev {
            Keymap {
                fd,
                size,
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            } => {
                st.keyboard = read_keymap(File::from(fd), size);
            }
            Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(k) = &mut st.keyboard {
                    k.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            RepeatInfo { rate, delay } => {
                st.period = (rate > 0).then(|| Duration::from_secs_f64(1. / rate.min(100) as f64));
                st.repeat_delay = Duration::from_millis(delay.max(0) as u64);
            }
            Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                st.press(key);
                if key != 28
                    && key != 96
                    && st.period.is_some()
                    && let Some(raw_code) = key.checked_add(8)
                    && st
                        .keyboard
                        .as_ref()
                        .is_some_and(|s| s.get_keymap().key_repeats(xkb::Keycode::new(raw_code)))
                {
                    st.repeat = Some((key, Instant::now() + st.repeat_delay));
                }
            }
            Key { key, .. } if st.repeat.is_some_and(|v| v.0 == key) => st.repeat = None,
            Leave { .. } => st.repeat = None,
            _ => {}
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_pointer::WlPointer,
        ev: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::Event::*;
        match ev {
            Enter {
                serial,
                surface_x,
                surface_y,
                ..
            } => {
                st.devices.serial = Some(serial);
                st.motion(surface_x, surface_y)
            }
            Motion {
                surface_x,
                surface_y,
                ..
            } => st.motion(surface_x, surface_y),
            Leave { .. } => {
                st.devices.serial = None;
                st.ui.pressed = Hit::None;
                st.motion(-1., -1.)
            }
            Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } if value != 0. => {
                // Accumulate fractional touchpad/smooth-wheel deltas (~10 units per line).
                st.scroll_accum += value;
                let lines = (st.scroll_accum / 10.).trunc() as isize;
                if lines != 0 {
                    st.scroll_accum -= lines as f64 * 10.;
                    st.scroll(lines.clamp(-6, 6));
                }
            }
            Button {
                button: 0x110,
                state: WEnum::Value(state),
                ..
            } => st.click(state == wl_pointer::ButtonState::Pressed),
            _ => {}
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        st: &mut Self,
        seat: &wl_seat::WlSeat,
        ev: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = ev
        {
            let d = &mut st.devices;
            if c.contains(wl_seat::Capability::Keyboard) {
                d.keys.get_or_insert_with(|| seat.get_keyboard(q, ()));
            } else if let Some(keys) = d.keys.take() {
                keys.release();
                st.repeat = None;
                st.keyboard = None;
            }
            if c.contains(wl_seat::Capability::Pointer) {
                if d.pointer.is_none() {
                    let pointer = seat.get_pointer(q, ());
                    d.cursor = d.manager.as_ref().map(|m| m.get_pointer(&pointer, q, ()));
                    d.pointer = Some(pointer);
                }
            } else if let Some(pointer) = d.pointer.take() {
                if let Some(cursor) = d.cursor.take() {
                    cursor.destroy()
                }
                pointer.release();
                d.serial = None;
            }
        }
    }
}
impl Dispatch<layer::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        st: &mut Self,
        p: &layer::ZwlrLayerSurfaceV1,
        ev: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            layer::Event::Configure { serial, .. } => {
                p.ack_configure(serial);
                st.configured = true;
                st.dirty = true;
            }
            layer::Event::Closed => st.done = true,
            _ => {}
        }
    }
}
impl Dispatch<wl_buffer::WlBuffer, usize> for State {
    fn event(
        st: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        st.busy[*i] = false;
    }
}
impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        st: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        st.frame = false;
        st.dirty = true;
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore cm::WpCursorShapeManagerV1);
delegate_noop!(State: ignore cursor::WpCursorShapeDeviceV1);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_and_escape() {
        let mut style = Style::load();
        style.speed = 0.;
        let mut st = State::new(Ui::new(style, Instant::now()));
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
        st.keyboard = Some(xkb::State::new(&map));
        st.press(30);
        st.keyboard.as_mut().unwrap().update_mask(1, 0, 0, 0, 0, 0);
        st.press(28);
        st.keyboard.as_mut().unwrap().update_mask(0, 0, 0, 0, 0, 0);
        st.press(48);
        assert_eq!(st.ui.draft.text, "a\nb");
        assert!(st.ui.expanded());
        st.press(14);
        assert_eq!(st.ui.draft.text, "a\n");
        st.press(1);
        assert!(st.ui.closed(Instant::now()));
    }
    #[test]
    fn model_menu_navigation_preserves_draft() {
        let mut style = Style::load();
        style.speed = 0.;
        let now = Instant::now();
        let mut st = State::new(Ui::new(style, now));
        st.ui.insert(now, "draft");
        st.ui.picker.groups =
            crate::models::parse("a-low A (Low)\na-high A (High)\nb-medium B (Medium)");
        st.bounds = Bounds::new(1., 1.);
        st.motion((st.bounds.x + 86.) as f64, (TOP + 30.) as f64);
        st.click(true);
        st.click(false);
        assert!(st.ui.picker.open);
        st.bounds.menu = true;
        st.bounds.h = 180.;
        st.bounds.family_count = 2;
        st.bounds.level_count = 2;
        assert_eq!(st.bounds.hit(st.bounds.x + 400., TOP + 130.), Hit::Level(1));
        st.ui.picker.right = true;
        st.ui.picker.step(1);
        assert_eq!(st.ui.picker.level, 1);
        assert_eq!(st.ui.draft.text, "draft");
    }
    #[test]
    fn click_controls() {
        let mut style = Style::load();
        style.speed = 0.;
        let mut st = State::new(Ui::new(style, Instant::now()));
        st.bounds = Bounds::new(1., 0.);
        for offset in [67., 29.] {
            st.motion(
                (st.bounds.x + st.bounds.w - offset) as f64,
                (TOP + 30.) as f64,
            );
            st.click(true);
            st.click(false);
        }
        assert!(st.ui.expanded());
        assert!(st.done);
    }
    #[test]
    fn dismiss_keeps_chat_and_manual_reset_forgets_it() {
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut st = State::new(Ui::new(style, now));
        st.conversation = Some("only-this-chat".into());
        st.ui.insert(now, "question");
        st.ui.submitted(now);
        st.ui.close(now);
        assert!(st.ui.closed(now));
        assert!(!st.done);
        st.ui.answered("answer received while hidden".into(), false);
        st.ui.reopen(now);
        assert!(!st.ui.closing());
        assert_eq!(st.conversation.as_deref(), Some("only-this-chat"));
        assert!(st.ui.chat.answer.contains("while hidden"));
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
        let mut kb = xkb::State::new(&map);
        kb.update_mask(4, 0, 0, 0, 0, 0);
        st.keyboard = Some(kb);
        st.press(49);
        assert!(st.conversation.is_none() && st.ui.chat.answer.is_empty());
        assert!(!st.done);
        st.press(16);
        assert!(st.done);
    }
    #[test]
    fn enter_retries_and_ctrl_n_keeps_visibility() {
        let now = Instant::now();
        let mut style = Style::load();
        style.speed = 0.;
        let mut st = State::new(Ui::new(style, now));
        st.ui.picker.active.id = "--invalid".into();
        st.ui.insert(now, "hello");
        st.ui.submitted(now);
        st.ui.answered("boom".into(), true);
        assert!(st.ui.retry());
        let turn_before = st.ui.turn;
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_names(&ctx, "evdev", "pc105", "us", "", None, 0).unwrap();
        st.keyboard = Some(xkb::State::new(&map));
        st.press(28);
        assert_eq!(st.ui.turn, turn_before + 1);
        assert_eq!(st.ui.chat.question, "hello");
        assert!(st.ui.draft.text.is_empty());
        st.keyboard.as_mut().unwrap().update_mask(4, 0, 0, 0, 0, 0);
        st.press(49);
        assert!(st.ui.chat.question.is_empty());
        assert_eq!(st.ui.show.at(now), 1.);
    }
}

delegate_noop!(State:ignore GrabManager);
impl Dispatch<grab::HyprlandFocusGrabV1, ()> for State {
    fn event(
        st: &mut Self,
        _: &grab::HyprlandFocusGrabV1,
        _: grab::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        st.grab_cleared = true;
        st.ui.close(Instant::now());
        st.dirty = true;
    }
}
