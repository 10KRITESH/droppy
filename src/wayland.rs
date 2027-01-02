mod dispatch;
mod gaze;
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
    pending_notice: Option<&'static str>,
    grab_cleared: bool,
    grab_released_while_open: bool,
    focus_gen: u64,
    frame_gen: u64,
    devices: Devices,
    layout: Layout,
    bounds: Bounds,
    pointer: (f32, f32),
    desktop_gaze: Option<(f32, f32)>,
    panel_offset: u32,
    pressed_send: Option<(bool, u64, String)>,
    pressed_link: Option<(std::sync::Arc<str>, u64)>,
    pressed_approval: Option<(u64, Hit)>,
    selection_scroll_at: Instant,
    scroll_accum: f64,
    saw_value120: bool,
    pending_axis: Option<f64>,
    caret_timer: Instant,
    blink_pending: bool,
    capture_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pending_capture: Option<crate::capture::CaptureRequest>,
    confirm_quit_until: Option<Instant>,
    #[cfg(test)]
    last_permission_decision: Option<crate::agy::PermissionDecision>,
    keyboard: Option<xkb::State>,
    compose: Option<xkb::compose::State>,
    repeat: Option<(u32, Instant)>,
    repeat_delay: Duration,
    period: Option<Duration>,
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
    if !config_ok || !config.provider.active.supports_images() {
        return None;
    }
    match command {
        ipc::Command::ToggleWithScreen => Some(CaptureRequest::Full),
        ipc::Command::ToggleRegion => Some(CaptureRequest::Region),
        ipc::Command::Toggle => CaptureRequest::from_mode(config.screen_capture),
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

fn configured_horizontal_anchor(config: &crate::config::Config) -> crate::config::HorizontalAnchor {
    config
        .appearance
        .as_ref()
        .map_or(crate::config::HorizontalAnchor::Center, |a| {
            a.horizontal_anchor
        })
}

fn apply_initial_config(
    app: &mut crate::app::App,
    config: crate::config::Config,
    reason: Option<&'static str>,
) {
    app.config = config;
    app.ui.invalid_config = reason.is_some();
    app.ui.sandbox_requested = app.config.sandbox_default;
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

const RECONNECT_BACKOFF: [Duration; 5] = [
    Duration::from_millis(100),
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

struct CompositorSession {
    conn: Connection,
    queue: wayland_client::EventQueue<State>,
    q: QueueHandle<State>,
    comp: wl_compositor::WlCompositor,
    manager: shell::ZwlrLayerShellV1,
    shm: wl_shm::WlShm,
    _seat: wl_seat::WlSeat,
    grab_manager: Option<GrabManager>,
    focus: Option<grab::HyprlandFocusGrabV1>,
    view: Option<View>,
}

impl CompositorSession {
    fn connect() -> Result<(Self, Option<cm::WpCursorShapeManagerV1>)> {
        let conn = Connection::connect_to_env().context("Connect to Wayland")?;
        let (globals, queue) = registry_queue_init::<State>(&conn)?;
        let q = queue.handle();
        let comp: wl_compositor::WlCompositor = globals.bind(&q, 4..=6, ())?;
        let manager: shell::ZwlrLayerShellV1 = globals.bind(&q, 1..=5, ())?;
        let shm: wl_shm::WlShm = globals.bind(&q, 1..=2, ())?;
        let _seat: wl_seat::WlSeat = globals.bind(&q, 5..=9, ())?;
        let grab_manager: Option<GrabManager> = globals.bind(&q, 1..=1, ()).ok();
        let cursor_manager: Option<cm::WpCursorShapeManagerV1> = globals.bind(&q, 1..=1, ()).ok();
        Ok((
            Self {
                conn,
                queue,
                q,
                comp,
                manager,
                shm,
                _seat,
                grab_manager,
                focus: None,
                view: None,
            },
            cursor_manager,
        ))
    }

    fn create_view(
        &self,
        margin_top: i32,
        anchor: crate::config::Anchor,
        horizontal_anchor: crate::config::HorizontalAnchor,
    ) -> Result<View> {
        View::new(
            &self.shm,
            &self.comp,
            &self.manager,
            &self.q,
            margin_top,
            anchor,
            horizontal_anchor,
        )
    }

    fn recreate_view(&mut self, st: &mut State, now: Instant, context: &str) -> bool {
        match self.create_view(
            configured_top_margin(&st.app.config),
            configured_anchor(&st.app.config),
            configured_horizontal_anchor(&st.app.config),
        ) {
            Ok(recreated) => {
                self.view = Some(recreated);
                st.grab_released_while_open = false;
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
}

fn transient_wayland_error(err: &wayland_client::backend::WaylandError) -> bool {
    matches!(err, wayland_client::backend::WaylandError::Io(e)
        if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted))
}

// A full socket needs a writable wake-up, even when the overlay is idle.
fn flush_wayland(
    queue: &wayland_client::EventQueue<State>,
) -> Result<bool, wayland_client::backend::WaylandError> {
    loop {
        match queue.flush() {
            Ok(()) => return Ok(false),
            Err(wayland_client::backend::WaylandError::Io(e))
                if e.kind() == ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(err) if transient_wayland_error(&err) => return Ok(true),
            Err(err) => return Err(err),
        }
    }
}

// Keep the provider and IPC responsive while no compositor is connected.
// Worker completion and provider output wake the loop before the next retry.
fn wait_for_reconnect(
    st: &mut State,
    ipc_server: &mut ipc::Server,
    capturing: bool,
    delay: Duration,
) -> Result<()> {
    let deadline = Instant::now() + delay;
    loop {
        st.tick_background(false, Instant::now());
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || st.done {
            return Ok(());
        }
        let mut fds: [PollFd<'_>; 6] =
            std::array::from_fn(|_| PollFd::new(&ipc_server.listener, PollFlags::IN));
        let mut count = 1;
        for ready in [
            st.app.warming.as_ref().map(|w| &w.ready),
            st.app.stopping.as_ref().map(|w| &w.ready),
        ]
        .into_iter()
        .flatten()
        {
            fds[count] = PollFd::new(ready, PollFlags::IN);
            count += 1;
        }
        let mut wait = remaining;
        if let Some(job) = &st.app.job {
            for (fd, flags) in job.poll_fds().into_iter().flatten() {
                fds[count] = PollFd::from_borrowed_fd(fd, flags);
                count += 1;
            }
            if let Some(timeout) = job.timeout() {
                wait = wait.min(timeout);
            }
        }
        if ipc_server.pending() {
            wait = wait.min(Duration::from_millis(10));
        }
        if st.app.discovery.is_some() {
            wait = wait.min(Duration::from_millis(50));
        }
        let timeout = Timespec::try_from(wait)?;
        match poll(&mut fds[..count], Some(&timeout)) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(err.into()),
            Ok(_) => {
                if !fds[0].revents().is_empty() || ipc_server.pending() {
                    ipc_server.poll_commands(|incoming| st.handle_ipc(incoming, false, capturing));
                    if st.done {
                        return Ok(());
                    }
                }
            }
        }
    }
}

fn reconnect(
    session: &mut Option<CompositorSession>,
    st: &mut State,
    capture: &mut Option<crate::worker::Worker<crate::capture::CaptureOutcome>>,
    ipc_server: &mut ipc::Server,
) -> Result<()> {
    if let Some(mut old) = session.take() {
        st.reset_view_interaction(&mut old.focus);
        drop(old);
    }
    st.keyboard = None;
    st.devices = Devices::default();
    st.grab_cleared = false;
    st.grab_released_while_open = false;
    st.view_closed = false;
    st.unconfigured_closes = 0;
    if capture.is_some() {
        st.capture_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        st.pending_capture = None;
    }

    let mut last_err = None;
    for (attempt, delay) in RECONNECT_BACKOFF.iter().enumerate() {
        wait_for_reconnect(st, ipc_server, capture.is_some(), *delay)?;
        if st.done {
            return Ok(());
        }
        match CompositorSession::connect() {
            Ok((mut next, cursor_manager)) => {
                st.devices.manager = cursor_manager;
                if !st.app.ui.closing()
                    && capture.is_none()
                    && st.pending_capture.is_none()
                    && !st.done
                {
                    let now = Instant::now();
                    if next.recreate_view(st, now, "after compositor reconnect") {
                        st.app.dirty = true;
                    }
                }
                if let Err(err) = flush_wayland(&next.queue) {
                    crate::log::line(&format!(
                        "wayland: reconnect attempt {} flush failed: {err}",
                        attempt + 1
                    ));
                    last_err = Some(err.into());
                    continue;
                }
                crate::log::line(&format!(
                    "wayland: reconnected to compositor on attempt {}",
                    attempt + 1
                ));
                *session = Some(next);
                return Ok(());
            }
            Err(err) => {
                crate::log::line(&format!(
                    "wayland: reconnect attempt {} failed: {err}",
                    attempt + 1
                ));
                last_err = Some(err);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Failed to reconnect to Wayland")))
}

enum LoopStep {
    Continue,
    Break,
    Reconnect(anyhow::Error),
}

pub fn run(cmd: ipc::Command) -> Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("No desktop runtime directory")?;
    let mut ipc_server = match ipc::open(Path::new(&dir), cmd)? {
        ipc::OpenOutcome::Owner(server) => server,
        ipc::OpenOutcome::Forwarded(reply) => {
            if cmd == ipc::Command::Reload && reply == ipc::Reply::Busy {
                anyhow::bail!("droppy could not reload settings");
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
    let (mut initial_session, cursor_manager) = CompositorSession::connect()?;
    let (loaded_config, config_reason) = crate::config::Config::load_with_reason();
    let initial_config_ok = loaded_config.is_some();
    let initial_config = loaded_config.unwrap_or_default();
    let initial_top_margin = configured_top_margin(&initial_config);
    let initial_anchor = configured_anchor(&initial_config);
    let initial_h_anchor = configured_horizontal_anchor(&initial_config);
    let initial_capture_req = capture_request(cmd, &initial_config, initial_config_ok);
    let mut starting = initial_capture_req.is_some();
    let mut capture: Option<crate::worker::Worker<crate::capture::CaptureOutcome>> = None;
    let mut was_hidden = false;
    let mut capture_is_region = false;
    initial_session.view = initial_capture_req
        .is_none()
        .then(|| initial_session.create_view(initial_top_margin, initial_anchor, initial_h_anchor))
        .transpose()?;
    flush_wayland(&initial_session.queue)?;
    let data = font::load()?;
    let mut face = font::Font::new(&data)?;
    let mut canvas = Pixmap::new(WIDTH, HEIGHT).context("Allocate canvas")?;
    let mut st = State::new(Ui::new(configured_style(&initial_config), Instant::now()));
    apply_initial_config(&mut st.app, initial_config, config_reason);
    st.pending_capture = initial_capture_req;
    if st.app.config.provider.pi_local.is_none() {
        st.app.ui.picker = crate::models::Picker::load();
    }
    if st.app.config.provider.active == crate::config::ProviderKind::Agy
        && (st.app.ui.picker.groups.is_empty() || st.app.ui.picker.cache_stale)
    {
        st.app.discover();
    }
    crate::log::line("startup: wayland session initialized");
    st.devices.manager = cursor_manager;
    let mut session = Some(initial_session);
    let mut tracker = None;
    let mut tracking = false;
    let loop_result: Result<()> = (|| {
        while let Some(s) = session.as_mut() {
            let step: Result<LoopStep> = (|| {
                if let Err(err) = s.queue.dispatch_pending(&mut st) {
                    match &err {
                        wayland_client::DispatchError::Backend(e) if transient_wayland_error(e) => {
                        }
                        wayland_client::DispatchError::Backend(
                            wayland_client::backend::WaylandError::Io(_),
                        ) => return Ok(LoopStep::Reconnect(err.into())),
                        _ => return Err(err.into()),
                    }
                }
                let now = Instant::now();
                if st.app.ui.notice.is_some_and(|(_, until)| now >= until) {
                    st.app.ui.notice = None;
                    st.app.dirty = true;
                }
                if st.done {
                    return Ok(LoopStep::Break);
                }
                // Ignore delayed key events from the unmapped surface during capture.
                if capture.is_some() {
                    st.pending_capture = None;
                }
                if let Some(req) = st.pending_capture.take() {
                    st.capture_cancel = Default::default();
                    was_hidden = s.view.is_none();
                    capture_is_region = matches!(req, crate::capture::CaptureRequest::Region);
                    st.reset_view_interaction(&mut s.focus);
                    let hidden = s.view.take().map(|old| {
                        drop(old);
                        let (sent, received) = std::sync::mpsc::channel();
                        s.conn.display().sync(&s.q, sent);
                        received
                    });
                    let cancelled = st.capture_cancel.clone();
                    let config = st.app.config.clone();
                    capture = Some(crate::worker::Worker::spawn("droppy-capture", move || {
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
                    let outcome = capture.take().map_or_else(
                        || crate::capture::CaptureOutcome::Failed("Capture worker failed".into()),
                        |worker| {
                            worker.join().unwrap_or_else(|_| {
                                crate::capture::CaptureOutcome::Failed(
                                    "Capture worker failed".into(),
                                )
                            })
                        },
                    );
                    let initial = std::mem::take(&mut starting);
                    let is_region = std::mem::take(&mut capture_is_region);
                    let outcome_ready = matches!(outcome, crate::capture::CaptureOutcome::Ready(_));
                    if st.capture_cancel.load(std::sync::atomic::Ordering::Relaxed)
                        || (matches!(outcome, crate::capture::CaptureOutcome::Cancelled)
                            && was_hidden)
                    {
                        if initial {
                            return Ok(LoopStep::Break);
                        }
                        return Ok(LoopStep::Continue);
                    }
                    let now = Instant::now();
                    if !matches!(outcome, crate::capture::CaptureOutcome::Cancelled) {
                        st.app
                            .ui
                            .set_attachment(attachment_from_capture(outcome), now);
                        if st.app.ui.attachment.visible() {
                            st.app.ui.set_expanded(now, true);
                        }
                        if is_region && outcome_ready && st.app.config.warn_region_capture {
                            st.app.ui.notify("Region capture skips ignore rules");
                        }
                    }
                    if (was_hidden || initial) && st.app.job.is_none() {
                        st.app.warmed = false;
                    }
                    st.configured = false;
                    st.frame = false;
                    st.view_closed = false;
                    if s.recreate_view(&mut st, now, "after capture") {
                        if initial || was_hidden || st.app.ui.closing() {
                            st.app.ui.reopen(now);
                        } else if outcome_ready {
                            st.app.ui.pip_cue = Some((PipCue::Capture, now));
                        }
                    }
                    return Ok(LoopStep::Continue);
                }
                if st.view_closed {
                    st.view_closed = false;
                    if capture.is_some() || st.pending_capture.is_some() {
                        return Ok(LoopStep::Continue);
                    }
                    let was_configured = st.configured;
                    if s.view.take().is_some() {
                        st.reset_view_interaction(&mut s.focus);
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
                            s.recreate_view(&mut st, now, "after output removal");
                        }
                    }
                }
                if st.grab_cleared || st.app.ui.closing() {
                    if let Some(g) = s.focus.take() {
                        st.focus_gen = st.focus_gen.wrapping_add(1);
                        g.destroy();
                    }
                    st.grab_cleared = false;
                }
                if st.app.ui.closed(now) && s.view.take().is_some() {
                    st.reset_view_interaction(&mut s.focus);
                    st.app.discovery = None;
                    st.app.ui.refreshing = false;
                }
                let follow = s.view.is_some()
                    && st.configured
                    && !st.app.ui.closing()
                    && st.app.ui.style.speed > 0.
                    && !st.pointer_over_panel();
                if follow != tracking {
                    tracking = follow;
                    tracker = if follow { gaze::Tracker::start() } else { None };
                    st.desktop_gaze = None;
                }
                if let Some(ref gaze) = tracker
                    && gaze.drain(&mut st.desktop_gaze)
                {
                    st.layout.request_gaze_frame();
                }
                st.tick_background(s.view.is_some(), now);
                st.render_frame(
                    &mut s.view,
                    &mut canvas,
                    &mut face,
                    &s.comp,
                    &s.q,
                    &s.grab_manager,
                    &mut s.focus,
                    now,
                );
                let blocked = match flush_wayland(&s.queue) {
                    Ok(blocked) => blocked,
                    Err(err @ wayland_client::backend::WaylandError::Io(_)) => {
                        return Ok(LoopStep::Reconnect(err.into()));
                    }
                    Err(err) => return Err(err.into()),
                };
                let Some(guard) = s.queue.prepare_read() else {
                    return Ok(LoopStep::Continue);
                };
                let mut fds: [PollFd<'_>; 17] =
                    std::array::from_fn(|_| PollFd::new(&s.conn, PollFlags::IN));
                if blocked {
                    fds[0] = PollFd::new(&s.conn, PollFlags::IN | PollFlags::OUT);
                }
                fds[1] = PollFd::new(&ipc_server.listener, PollFlags::IN);
                let mut nfds = 2usize;
                for ready in [
                    st.app.folders.as_ref().map(|w| &w.ready),
                    st.settings.as_ref().map(|w| &w.ready),
                    st.notification.as_ref().map(|w| &w.ready),
                    st.app.saving.as_ref().map(|w| &w.ready),
                    st.app.stopping.as_ref().map(|w| &w.ready),
                    st.app.warming.as_ref().map(|w| &w.ready),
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
                if let Some(ref gaze) = tracker {
                    fds[nfds] = PollFd::new(&gaze.socket, PollFlags::IN);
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
                let waiting_empty = s.view.is_some()
                    && st.app.ui.chat.waiting
                    && st.app.ui.expanded()
                    && (st.app.ui.chat.answer.is_empty()
                        || st
                            .app
                            .ui
                            .chat
                            .steps
                            .iter()
                            .any(|step| step.status == crate::ui::ToolStatus::Running));
                let timeout =
                    st.poll_timeout(s.view.is_some(), ipc_server.pending(), waiting_empty);
                match poll(&mut fds[..nfds], timeout.as_ref()) {
                    Err(rustix::io::Errno::INTR) => return Ok(LoopStep::Continue),
                    Ok(0) => {
                        if waiting_empty {
                            st.app.dirty = true;
                        }
                    }
                    r => {
                        r?;
                    }
                }
                let wayland_ready = !(fds[0].revents() - PollFlags::OUT).is_empty();
                if !fds[1].revents().is_empty() || ipc_server.pending() {
                    let view_present = s.view.is_some();
                    let capturing = capture.is_some();
                    let prev_placement = (
                        configured_top_margin(&st.app.config),
                        configured_anchor(&st.app.config),
                        configured_horizontal_anchor(&st.app.config),
                    );
                    ipc_server
                        .poll_commands(|incoming| st.handle_ipc(incoming, view_present, capturing));
                    let next_placement = (
                        configured_top_margin(&st.app.config),
                        configured_anchor(&st.app.config),
                        configured_horizontal_anchor(&st.app.config),
                    );
                    if next_placement != prev_placement {
                        st.desktop_gaze = None;
                        if let Some(ref gaze) = tracker {
                            gaze.reset();
                        }
                        if let Some(ref v) = s.view {
                            v.set_placement(next_placement.0, next_placement.1, next_placement.2);
                            st.app.dirty = true;
                        }
                    }
                }
                if s.view.is_none()
                    && capture.is_none()
                    && st.pending_capture.is_none()
                    && !st.app.ui.closing()
                    && !st.done
                {
                    s.recreate_view(&mut st, Instant::now(), "reopen");
                }
                if wayland_ready {
                    match guard.read() {
                        Ok(_) => {}
                        Err(e) if transient_wayland_error(&e) => {}
                        Err(e @ wayland_client::backend::WaylandError::Io(_)) => {
                            return Ok(LoopStep::Reconnect(e.into()));
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                Ok(LoopStep::Continue)
            })();
            match step? {
                LoopStep::Continue => {}
                LoopStep::Break => break,
                LoopStep::Reconnect(err) => {
                    crate::log::line("wayland: compositor disconnected; reconnecting");
                    crate::log::line(&format!("wayland: disconnect cause: {err}"));
                    reconnect(&mut session, &mut st, &mut capture, &mut ipc_server)?;
                    if st.done {
                        break;
                    }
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
    if let Some(g) = session.as_mut().and_then(|s| s.focus.take()) {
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
    let flush_result = if let Some(mut session) = session.take() {
        drop(session.view.take());
        flush_wayland(&session.queue).map(|_| ())
    } else {
        Ok(())
    };
    loop_result?;
    flush_result?;
    Ok(())
}

impl State {
    // A Hyprland focus grab can emit a synthetic enter and out-of-panel
    // motion without a subsequent leave, even when the mouse is far away.
    fn pointer_over_panel(&self) -> bool {
        let (x, y) = self.pointer;
        let b = &self.bounds;
        x >= b.x && x < b.x + b.w && y >= TOP && y < TOP + b.h
    }

    pub(super) fn reset_pointer_interaction(&mut self) {
        if self.app.ui.selected_text.is_none() {
            self.app.ui.clear_selection();
        }
        self.scroll_accum = 0.;
        self.saw_value120 = false;
        self.pending_axis = None;
        self.devices.serial = None;
        if self.pointer.0 >= 0. && self.app.ui.style.speed > 0. {
            self.app.dirty = true;
        }
        self.pointer = (-1., -1.);
        self.pressed_send = None;
        self.pressed_link = None;
        self.pressed_approval = None;
        self.app.ui.pressed = Hit::None;
        self.app.ui.hover = Hit::None;
        self.app.ui.hovered_url = None;
    }

    fn reset_view_interaction(&mut self, focus: &mut Option<grab::HyprlandFocusGrabV1>) {
        if let Some(g) = focus.take() {
            g.destroy();
        }
        self.configured = false;
        self.frame = false;
        self.frame_gen = self.frame_gen.wrapping_add(1);
        self.focus_gen = self.focus_gen.wrapping_add(1);
        self.grab_released_while_open = false;
        self.repeat = None;
        self.reset_pointer_interaction();
        self.panel_offset = 0;
        self.bounds = Bounds::new(0., 0.);
    }

    pub(super) fn finish_copy(&mut self, outcome: Option<CopyOutcome>, now: Instant) {
        match outcome {
            Some(CopyOutcome::Done(Action::Cut(text, range)))
                if self.app.ui.draft.text == text && self.app.ui.draft.range() == range =>
            {
                self.app.ui.draft.insert("");
                self.app.ui.sync_send_fill(now);
                self.app.dirty = true;
            }
            Some(CopyOutcome::Done(Action::Block(idx, code))) => {
                // The copied block may have moved or scrolled out of view.
                let (live, block_idx) = self
                    .layout
                    .copy_targets
                    .get(idx)
                    .filter(|t| t.text == code)
                    .map_or((code, None), |t| (t.text.clone(), t.block_idx));
                self.app
                    .ui
                    .copy_pulse
                    .trigger(now, 190., self.app.ui.style.speed);
                self.app.ui.copied_block = Some(live);
                self.app.ui.copied_block_idx = block_idx;
                self.app.copied_at = Some(now);
                self.app.dirty = true;
            }
            Some(CopyOutcome::Done(Action::Selection)) => {
                self.app.ui.notify("Selection copied");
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
                self.confirm_quit_until = Some(now + crate::ui::NOTICE_DURATION);
                self.app.ui.notify("Task running — press again to quit");
                self.app.dirty = true;
            }
        } else {
            self.confirm_quit_until = None;
            self.done = true;
        }
    }

    pub(super) fn on_focus_grab_cleared(&mut self, grab_gen: u64, now: Instant) {
        if grab_gen == self.focus_gen {
            self.grab_cleared = true;
            if self.app.config.close_on_focus_loss {
                self.dismiss(now);
            } else {
                self.grab_released_while_open = true;
            }
        }
    }

    pub(super) fn should_grab_focus(&self, has_focus: bool) -> bool {
        !has_focus && !self.app.ui.closing() && !self.grab_released_while_open
    }

    fn dismiss(&mut self, now: Instant) {
        self.pending_capture = None;
        self.grab_released_while_open = false;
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
            pending_notice: None,
            grab_cleared: false,
            grab_released_while_open: false,
            focus_gen: 0,
            frame_gen: 0,
            devices: Devices::default(),
            layout: Layout::default(),
            bounds: Bounds::new(0., 0.),
            pointer: (-1., -1.),
            desktop_gaze: None,
            panel_offset: 0,
            pressed_send: None,
            pressed_link: None,
            pressed_approval: None,
            selection_scroll_at: Instant::now(),
            scroll_accum: 0.,
            saw_value120: false,
            pending_axis: None,
            caret_timer: Instant::now(),
            blink_pending: false,
            capture_cancel: Default::default(),
            pending_capture: None,
            confirm_quit_until: None,
            #[cfg(test)]
            last_permission_decision: None,
            keyboard: None,
            compose: None,
            repeat: None,
            repeat_delay: Duration::from_millis(400),
            period: None,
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

#[cfg(test)]
mod state_reset_tests {
    use super::*;

    #[test]
    fn reset_pointer_interaction_clears_axis_state() {
        let now = Instant::now();
        let mut st = State::new(Ui::new(
            configured_style(&crate::config::Config::default()),
            now,
        ));
        st.scroll_accum = 4.5;
        st.saw_value120 = true;
        st.pending_axis = Some(15.);

        st.reset_pointer_interaction();

        assert_eq!(st.scroll_accum, 0.);
        assert!(!st.saw_value120);
        assert_eq!(st.pending_axis, None);
    }
}
