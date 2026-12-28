mod dispatch;
mod input;
mod runtime;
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
    settings: Option<crate::worker::Worker<bool>>,
    notification: Option<crate::worker::Worker<()>>,
    grab_cleared: bool,
    focus_gen: u64,
    frame_gen: u64,
    devices: Devices,
    layout: Layout,
    bounds: Bounds,
    pointer: (f32, f32),
    pressed_send: Option<(bool, u64, String)>,
    pressed_link: Option<(std::sync::Arc<str>, u64)>,
    pressed_approval: Option<(u64, Hit)>,
    scroll_accum: f64,
    caret_timer: Instant,
    capture_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_capture: Option<crate::capture::CaptureRequest>,
    confirm_quit_until: Option<Instant>,
    #[cfg(test)]
    last_permission_decision: Option<crate::agy::PermissionDecision>,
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

fn configured_style(config: &crate::config::Config) -> Style {
    let style = Style::load();
    match &config.appearance {
        Some(appearance) => style.with_appearance(appearance),
        None => style,
    }
}

fn configured_top_margin(config: &crate::config::Config) -> i32 {
    config
        .appearance
        .as_ref()
        .map_or(0, |a| i32::from(a.top_margin.min(80).saturating_sub(16)))
}

fn configured_anchor(config: &crate::config::Config) -> crate::config::Anchor {
    config
        .appearance
        .as_ref()
        .map_or(crate::config::Anchor::Top, |a| a.anchor)
}

fn apply_initial_config(
    app: &mut crate::app::App,
    config: crate::config::Config,
    reason: Option<&'static str>,
) {
    app.config = config;
    app.ui.quick_prompts = app.config.quick_prompts.clone();
    app.apply_ui_prefs();
    app.set_approval(app.config.auto_approve_default);
    if app.config.start_expanded {
        app.ui.set_expanded(Instant::now(), true);
    }
    if let Some(reason) = reason {
        app.ui.notify(reason);
    }
}

fn recreate_view<F: Fn(i32, crate::config::Anchor) -> Result<View>>(
    create_view: &F,
    st: &mut State,
    view: &mut Option<View>,
    now: Instant,
    context: &str,
) -> bool {
    match create_view(
        configured_top_margin(&st.app.config),
        configured_anchor(&st.app.config),
    ) {
        Ok(recreated) => {
            *view = Some(recreated);
            st.app.dirty = true;
            true
        }
        Err(err) => {
            crate::log::line(&format!(
                "wayland: failed to recreate layer surface ({context}): {err}"
            ));
            st.app.ui.close(now);
            false
        }
    }
}

pub fn run(cmd: ipc::Command) -> Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("No desktop runtime directory")?;
    let mut ipc_server = match ipc::open(Path::new(&dir), cmd)? {
        ipc::OpenOutcome::Owner(server) => server,
        ipc::OpenOutcome::Forwarded(reply) => {
            if cmd == ipc::Command::Reload && reply == ipc::Reply::Busy {
                anyhow::bail!("Dropy could not reload settings");
            }
            if matches!(
                cmd,
                ipc::Command::Status
                    | ipc::Command::Reload
                    | ipc::Command::CancelTask
                    | ipc::Command::RevokeGrants
            ) || matches!(reply, ipc::Reply::Busy)
            {
                println!("{}", serde_json::to_string(&reply)?);
            }
            return Ok(());
        }
        ipc::OpenOutcome::NotRunning => {
            if matches!(
                cmd,
                ipc::Command::Status
                    | ipc::Command::Reload
                    | ipc::Command::CancelTask
                    | ipc::Command::RevokeGrants
            ) {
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

    let create_view = |margin_top: i32, anchor: crate::config::Anchor| {
        View::new(&shm, &comp, &manager, &q, margin_top, anchor)
    };
    let (loaded_config, config_reason) = crate::config::Config::load_with_reason();
    let initial_config_ok = loaded_config.is_some();
    let initial_config = loaded_config.unwrap_or_default();
    let initial_top_margin = configured_top_margin(&initial_config);
    let initial_anchor = configured_anchor(&initial_config);
    let initial_capture_req = capture_request(cmd, &initial_config, initial_config_ok);
    let mut starting = initial_capture_req.is_some();
    let mut capture: Option<crate::worker::Worker<crate::capture::CaptureOutcome>> = None;
    let mut was_hidden = false;
    let mut capture_is_region = false;
    let mut view = initial_capture_req
        .is_none()
        .then(|| create_view(initial_top_margin, initial_anchor))
        .transpose()?;
    queue.flush()?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate canvas")?;
    let mut st = State::new(Ui::new(configured_style(&initial_config), Instant::now()));
    apply_initial_config(&mut st.app, initial_config, config_reason);
    st.pending_capture = initial_capture_req;
    st.app.ui.picker = crate::models::Picker::load();
    crate::log::line("startup: wayland session initialized");
    st.devices.manager = globals.bind(&q, 1..=1, ()).ok();
    let loop_result: Result<()> = (|| {
        loop {
            queue.dispatch_pending(&mut st)?;
            let now = Instant::now();
            if st.app.ui.notice.is_some_and(|(_, until)| now >= until) {
                st.app.ui.notice = None;
                st.app.dirty = true;
            }
            if st.done {
                break;
            }
            // Ignore delayed key events from the unmapped surface during capture.
            if capture.is_some() {
                st.pending_capture = None;
            }
            if let Some(req) = st.pending_capture.take() {
                st.capture_cancel = Default::default();
                was_hidden = view.is_none();
                capture_is_region = matches!(req, crate::capture::CaptureRequest::Region);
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
                let is_region = std::mem::take(&mut capture_is_region);
                let outcome_ready = matches!(outcome, crate::capture::CaptureOutcome::Ready(_));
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
                    if is_region && outcome_ready && st.app.config.warn_region_capture {
                        st.app.ui.notify("Region capture skips ignore rules");
                    }
                }
                if st.app.job.is_none() {
                    st.app.warmed = false;
                }
                st.buffer_damage = [crate::render::Damage::FULL; 2];
                st.configured = false;
                st.frame = false;
                st.view_closed = false;
                let now = Instant::now();
                if recreate_view(&create_view, &mut st, &mut view, now, "after capture") {
                    st.app.ui.reopen(now);
                }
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
                    } else {
                        recreate_view(
                            &create_view,
                            &mut st,
                            &mut view,
                            now,
                            "after output removal",
                        );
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
            st.tick_background(view.is_some(), now);
            st.render_frame(
                &mut view,
                &mut canvas,
                &mut face,
                &comp,
                &q,
                &grab_manager,
                &mut focus,
                now,
            );
            queue.flush()?;
            let Some(guard) = queue.prepare_read() else {
                continue;
            };
            let mut fds: [PollFd<'_>; 16] =
                std::array::from_fn(|_| PollFd::new(&conn, PollFlags::IN));
            fds[1] = PollFd::new(&ipc_server.listener, PollFlags::IN);
            let mut nfds = 2usize;
            for ready in [
                st.settings.as_ref().map(|w| &w.ready),
                st.notification.as_ref().map(|w| &w.ready),
                st.app.saving.as_ref().map(|w| &w.ready),
                st.app.stopping.as_ref().map(|w| &w.ready),
                capture.as_ref().map(|w| &w.ready),
                st.app.copy.as_ref().and_then(CopyJob::ready),
                st.app.paste.as_ref().and_then(PasteJob::ready),
            ]
            .into_iter()
            .flatten()
            {
                fds[nfds] = PollFd::new(ready, PollFlags::IN);
                nfds += 1;
            }
            if let Some(job) = &st.app.job {
                for (fd, flags) in job.poll_fds().into_iter().flatten() {
                    fds[nfds] = PollFd::from_borrowed_fd(fd, flags);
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
            let waiting_empty = view.is_some()
                && st.app.ui.chat.waiting
                && st.app.ui.chat.answer.is_empty()
                && st.app.ui.expanded();
            let timeout = st.poll_timeout(view.is_some(), ipc_server.pending(), waiting_empty);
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
                let view_present = view.is_some();
                let capturing = capture.is_some();
                let prev_placement = (
                    configured_top_margin(&st.app.config),
                    configured_anchor(&st.app.config),
                );
                ipc_server
                    .poll_commands(|incoming| st.handle_ipc(incoming, view_present, capturing));
                let next_placement = (
                    configured_top_margin(&st.app.config),
                    configured_anchor(&st.app.config),
                );
                if next_placement != prev_placement
                    && let Some(ref v) = view
                {
                    v.set_placement(next_placement.0, next_placement.1);
                }
            }
            if view.is_none()
                && capture.is_none()
                && st.pending_capture.is_none()
                && !st.app.ui.closing()
                && !st.done
            {
                recreate_view(&create_view, &mut st, &mut view, Instant::now(), "reopen");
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
        Ok(())
    })();
    st.capture_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(worker) = capture.take() {
        let _ = worker.join();
    }
    if let Some(g) = focus {
        g.destroy();
    }
    if let Some(disc) = st.app.discovery.take() {
        disc.shutdown();
    }
    st.app.ui.refreshing = false;
    if let Some(copy) = st.app.copy.take() {
        copy.cancel_and_join();
    }
    if let Some(paste) = st.app.paste.take() {
        paste.cancel_and_join();
    }
    st.app.stop_job_async();
    if let Some(stop) = st.app.stopping.take() {
        let _ = stop.join();
    }
    if let Some(save) = st.app.saving.take() {
        let _ = save.join();
    }
    drop(view);
    let flush_result = queue.flush();
    loop_result?;
    flush_result?;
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
        self.pressed_send = None;
        self.pressed_link = None;
        self.pressed_approval = None;
        self.app.ui.pressed = Hit::None;
        self.app.ui.hover = Hit::None;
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

    pub(super) fn request_quit(&mut self, now: Instant) {
        if self.app.config.confirm_quit_active && self.app.ui.chat.waiting {
            if self.confirm_quit_until.is_some_and(|until| now < until) {
                self.confirm_quit_until = None;
                self.done = true;
            } else {
                self.confirm_quit_until = Some(now + Duration::from_secs(4));
                self.app.ui.notify("Task running — press again to quit");
                self.app.dirty = true;
            }
        } else {
            self.confirm_quit_until = None;
            self.done = true;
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
            settings: None,
            notification: None,
            grab_cleared: false,
            focus_gen: 0,
            frame_gen: 0,
            devices: Devices::default(),
            layout: Layout::default(),
            bounds: Bounds::new(0., 0.),
            pointer: (-1., -1.),
            pressed_send: None,
            pressed_link: None,
            pressed_approval: None,
            scroll_accum: 0.,
            caret_timer: Instant::now(),
            capture_cancel: Default::default(),
            pending_capture: None,
            confirm_quit_until: None,
            #[cfg(test)]
            last_permission_decision: None,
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
