// In-memory screenshot capture: native zwlr_screencopy_manager_v1 first
// (matching the focused monitor on multi-monitor setups), with automatic grim
// fallback and slurp for interactive region capture. Never writes to disk.
use crate::config::{Config, ScreenMode};
use anyhow::{Context, Result, bail};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    io,
    os::fd::AsFd,
    process::Command,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as sc_frame, zwlr_screencopy_manager_v1 as sc_mgr,
};
use zeroize::{Zeroize, Zeroizing};

pub const THUMB_W: usize = 36;
pub const THUMB_H: usize = 22;
const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
const CMD_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Screenshot {
    pub jpeg_b64: String,
    pub window_label: Option<String>,
    pub thumb: Box<[u8]>, // THUMB_W * THUMB_H * 4 premultiplied RGBA
    pub dims: (u32, u32),
    pub jpeg_bytes: usize,
}

#[derive(Clone, Debug)]
pub enum CaptureRequest {
    Full,
    Window,
    Region,
}

impl Drop for Screenshot {
    fn drop(&mut self) {
        self.jpeg_b64.zeroize();
        self.thumb.zeroize();
        self.window_label.zeroize();
        self.dims = (0, 0);
        self.jpeg_bytes = 0;
    }
}

impl CaptureRequest {
    pub fn from_mode(mode: ScreenMode) -> Option<Self> {
        match mode {
            ScreenMode::Auto => Some(Self::Full),
            ScreenMode::Window => Some(Self::Window),
            ScreenMode::Manual => None,
        }
    }
}

pub enum CaptureOutcome {
    Ready(Screenshot),
    SkippedPrivate,
    Cancelled,
    Failed(String),
}

mod image;
mod privacy;
use image::{
    encode_from_rgb, encode_jpeg_with_thumb, shm_to_rgb_scaled, validate_dimensions, validate_shm,
};
use privacy::{checked_desktop, window_label};

pub fn capture_sync(
    req: CaptureRequest,
    config: &Config,
    cancel: &Arc<AtomicBool>,
) -> CaptureOutcome {
    if cancel.load(Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    if config.capture_delay_ms > 0 {
        let deadline = Instant::now() + Duration::from_millis(u64::from(config.capture_delay_ms));
        loop {
            if cancel.load(Ordering::Relaxed) {
                return CaptureOutcome::Cancelled;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            std::thread::sleep(deadline.duration_since(now).min(Duration::from_millis(20)));
        }
    }
    let started = Instant::now();
    // A manually selected region is an explicit opt-in, without window metadata.
    let desktop = if matches!(req, CaptureRequest::Region) {
        None
    } else {
        let Some(snapshot) = checked_desktop(config, cancel) else {
            if cancel.load(Ordering::Relaxed) {
                return CaptureOutcome::Cancelled;
            }
            return CaptureOutcome::SkippedPrivate;
        };
        Some(snapshot)
    };
    let monitor = desktop.as_ref().map(|d| &d.monitor);
    let label = desktop.as_ref().and_then(|d| window_label(&d.win));
    let region_geom = match req {
        CaptureRequest::Region => match select_region(cancel) {
            Ok(Some(g)) => Some(g),
            Ok(None) => return CaptureOutcome::Cancelled,
            Err(e) => return CaptureOutcome::Failed(format!("{e:#}")),
        },
        CaptureRequest::Window => {
            let Some(snap) = &desktop else {
                return CaptureOutcome::SkippedPrivate;
            };
            let (Some([x, y]), Some([w, h])) = (snap.win.at, snap.win.size) else {
                return CaptureOutcome::SkippedPrivate;
            };
            if w <= 0 || h <= 0 || x.checked_add(w).is_none() || y.checked_add(h).is_none() {
                return CaptureOutcome::SkippedPrivate;
            }
            Some((x, y, w, h))
        }
        CaptureRequest::Full => None,
    };

    if cancel.load(Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    let encoded = if matches!(req, CaptureRequest::Region) {
        let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
        capture_grim(g.as_deref(), None, cancel).and_then(|(rgb, w, h)| {
            encode_from_rgb(
                &rgb,
                w,
                h,
                config.max_image_width,
                config.jpeg_quality,
                label.clone(),
            )
        })
    } else {
        let screencopy = match (region_geom, monitor.as_ref()) {
            (Some(g), Some(m)) => match monitor_local_region(g, (m.x, m.y), m.logical_size()) {
                Some(local) => capture_screencopy(
                    Some(m.name.as_str()),
                    Some(local),
                    config.max_image_width,
                    config.jpeg_quality,
                    label.clone(),
                    cancel,
                ),
                None => Err(anyhow::anyhow!("Window outside focused monitor")),
            },
            (local, m) => capture_screencopy(
                m.map(|m| m.name.as_str()),
                local,
                config.max_image_width,
                config.jpeg_quality,
                label.clone(),
                cancel,
            ),
        };
        screencopy.or_else(|e| {
            if cancel.load(Ordering::Relaxed) {
                bail!("Cancelled");
            }
            crate::log::line(&format!("capture: screencopy fallback to grim: {e:#}"));
            let clamped = match (region_geom, monitor.as_ref()) {
                (Some(g), Some(m)) => clamped_global_region(g, (m.x, m.y), m.logical_size())
                    .ok_or_else(|| anyhow::anyhow!("Window outside focused monitor"))?,
                (Some(g), None) => g,
                (None, _) => {
                    let out_name = monitor.as_ref().map(|m| m.name.as_str());
                    return capture_grim(None, out_name, cancel).and_then(|(rgb, w, h)| {
                        encode_from_rgb(
                            &rgb,
                            w,
                            h,
                            config.max_image_width,
                            config.jpeg_quality,
                            label,
                        )
                    });
                }
            };
            let g = format!("{},{} {}x{}", clamped.0, clamped.1, clamped.2, clamped.3);
            capture_grim(Some(&g), None, cancel).and_then(|(rgb, w, h)| {
                encode_from_rgb(
                    &rgb,
                    w,
                    h,
                    config.max_image_width,
                    config.jpeg_quality,
                    label,
                )
            })
        })
    };

    if cancel.load(Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    match encoded {
        Ok((shot, sw, sh)) => {
            if desktop.is_some() && checked_desktop(config, cancel) != desktop {
                if cancel.load(Ordering::Relaxed) {
                    return CaptureOutcome::Cancelled;
                }
                return CaptureOutcome::SkippedPrivate;
            }
            crate::log::line(&format!(
                "capture: ok ({sw}x{sh} -> {} B b64) in {}ms",
                shot.jpeg_b64.len(),
                started.elapsed().as_millis()
            ));
            CaptureOutcome::Ready(shot)
        }
        Err(e) => {
            crate::log::line(&format!("capture: failed: {e:#}"));
            CaptureOutcome::Failed(format!("{e:#}"))
        }
    }
}

fn clamped_global_region(
    rect: (i32, i32, i32, i32),
    monitor_origin: (i32, i32),
    monitor_size: Option<(i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    let (lx, ly, lw, lh) = monitor_local_region(rect, monitor_origin, monitor_size)?;
    Some((
        monitor_origin.0.checked_add(lx)?,
        monitor_origin.1.checked_add(ly)?,
        lw,
        lh,
    ))
}

fn monitor_local_region(
    (x, y, w, h): (i32, i32, i32, i32),
    monitor_origin: (i32, i32),
    monitor_size: Option<(i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    let x0 = i64::from(x).checked_sub(i64::from(monitor_origin.0))?;
    let y0 = i64::from(y).checked_sub(i64::from(monitor_origin.1))?;
    let x1 = x0.checked_add(i64::from(w))?;
    let y1 = y0.checked_add(i64::from(h))?;
    let rx0 = x0.max(0);
    let ry0 = y0.max(0);
    let (rx1, ry1) = match monitor_size {
        Some((mw, mh)) => {
            if mw <= 0 || mh <= 0 {
                return None;
            }
            (x1.min(i64::from(mw)), y1.min(i64::from(mh)))
        }
        None => (x1, y1),
    };
    let rw = rx1.checked_sub(rx0)?;
    let rh = ry1.checked_sub(ry0)?;
    if rw <= 0 || rh <= 0 {
        return None;
    }
    Some((
        i32::try_from(rx0).ok()?,
        i32::try_from(ry0).ok()?,
        i32::try_from(rw).ok()?,
        i32::try_from(rh).ok()?,
    ))
}

fn select_region(cancel: &AtomicBool) -> Result<Option<(i32, i32, i32, i32)>> {
    let mut cmd = Command::new("slurp");
    crate::desktop_filter_env(&mut cmd);
    cmd.args(["-f", "%x,%y %wx%h"]);
    let (out, status) =
        crate::agy::collect_stdout(cmd, 1024, Duration::from_secs(60), Some(cancel))?;
    if status.code() == Some(1) && out.is_empty() {
        return Ok(None);
    }
    if !status.success() {
        bail!("Region selector exited with {status}");
    }
    let text = String::from_utf8_lossy(&out);
    let mut parts = text.trim().split(' ');
    let (Some(pos), Some(size)) = (parts.next(), parts.next()) else {
        bail!("Invalid region selection");
    };
    let Some((x, y)) = pos.split_once(',') else {
        bail!("Invalid region selection");
    };
    let Some((w, h)) = size.split_once('x') else {
        bail!("Invalid region selection");
    };
    let parsed = (
        x.parse::<i32>()?,
        y.parse::<i32>()?,
        w.parse::<i32>()?,
        h.parse::<i32>()?,
    );
    Ok((parsed.2 > 0 && parsed.3 > 0).then_some(parsed))
}

// Each destination pixel ends before the following source pixel. Retain
// the decoded allocation rather than holding a second full-frame RGB buffer.
fn compact_rgba(buf: &mut Vec<u8>, frame_bytes: usize) {
    let count = frame_bytes / 4;
    for i in 0..count {
        buf.copy_within(4 * i..4 * i + 3, 3 * i);
    }
    buf[3 * count..].zeroize();
    buf.truncate(3 * count);
}

fn capture_grim(
    geometry: Option<&str>,
    output: Option<&str>,
    cancel: &AtomicBool,
) -> Result<(Zeroizing<Vec<u8>>, u32, u32)> {
    let mut cmd = Command::new("grim");
    crate::desktop_filter_env(&mut cmd);
    if let Some(g) = geometry {
        cmd.args(["-g", g]);
    } else if let Some(o) = output {
        if o.is_empty() || o.starts_with('-') || o.chars().any(char::is_control) {
            bail!("Invalid output name");
        }
        cmd.args(["-o", o]);
    } else {
        bail!("Missing capture target");
    }
    cmd.arg("-");
    let (png_bytes, status) =
        crate::agy::collect_stdout_zeroized(cmd, MAX_PNG_BYTES, CMD_TIMEOUT, Some(cancel))
            .context("grim failed")?;
    if !status.success() || cancel.load(Ordering::Relaxed) {
        bail!("grim interrupted or unsuccessful");
    }
    let mut decoder = png::Decoder::new(io::Cursor::new(png_bytes.as_slice()));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().context("Decode grim PNG")?;
    let buf_size = reader
        .output_buffer_size()
        .context("PNG output size missing")?;
    let (w, h) = reader.info().size();
    validate_dimensions(w, h)?;
    if buf_size > 64 * 1024 * 1024 {
        bail!("Oversized PNG");
    }
    let mut buf = Zeroizing::new(vec![0u8; buf_size]);
    let info = reader.next_frame(&mut buf).context("Read PNG frame")?;
    drop(reader);
    drop(png_bytes);
    let pixels = &buf[..info.buffer_size()];
    let mut rgb = Zeroizing::new(Vec::new());
    match info.color_type {
        png::ColorType::Rgb => {
            buf.truncate(info.buffer_size());
            return Ok((buf, info.width, info.height));
        }
        png::ColorType::Rgba => {
            compact_rgba(&mut buf, info.buffer_size());
            return Ok((buf, info.width, info.height));
        }
        png::ColorType::Grayscale => {
            rgb.reserve_exact(pixels.len() * 3);
            for &g in pixels {
                rgb.extend_from_slice(&[g, g, g]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            rgb.reserve_exact((pixels.len() / 2) * 3);
            for p in pixels.as_chunks::<2>().0 {
                rgb.extend_from_slice(&[p[0], p[0], p[0]]);
            }
        }
        _ => bail!("Unsupported PNG color type"),
    }
    drop(buf);
    Ok((rgb, info.width, info.height))
}

// --- Native zwlr_screencopy_manager_v1 backend ---

#[derive(Default)]
struct ScState {
    outputs: Vec<(wl_output::WlOutput, Option<String>)>,
    format: Option<wl_shm::Format>,
    width: u32,
    height: u32,
    stride: u32,
    y_invert: bool,
    buffer_done: bool,
    ready: bool,
    failed: bool,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ScState {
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
delegate_noop!(ScState: ignore wl_shm::WlShm);
delegate_noop!(ScState: ignore wl_shm_pool::WlShmPool);
delegate_noop!(ScState: ignore wl_buffer::WlBuffer);
delegate_noop!(ScState: ignore sc_mgr::ZwlrScreencopyManagerV1);

impl Dispatch<wl_output::WlOutput, usize> for ScState {
    fn event(
        st: &mut Self,
        _: &wl_output::WlOutput,
        ev: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = ev
            && let Some(entry) = st.outputs.get_mut(*idx)
        {
            entry.1 = Some(name);
        }
    }
}

impl Dispatch<sc_frame::ZwlrScreencopyFrameV1, ()> for ScState {
    fn event(
        st: &mut Self,
        _: &sc_frame::ZwlrScreencopyFrameV1,
        ev: sc_frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match ev {
            sc_frame::Event::Buffer {
                format: WEnum::Value(fmt),
                width,
                height,
                stride,
            } => {
                if matches!(
                    fmt,
                    wl_shm::Format::Xrgb8888
                        | wl_shm::Format::Argb8888
                        | wl_shm::Format::Xbgr8888
                        | wl_shm::Format::Abgr8888
                ) {
                    st.format = Some(fmt);
                    st.width = width;
                    st.height = height;
                    st.stride = stride;
                }
            }
            sc_frame::Event::Flags {
                flags: WEnum::Value(flags),
            } => {
                st.y_invert = flags.contains(sc_frame::Flags::YInvert);
            }
            sc_frame::Event::BufferDone => st.buffer_done = true,
            sc_frame::Event::Ready { .. } => st.ready = true,
            sc_frame::Event::Failed => st.failed = true,
            _ => {}
        }
    }
}

fn interrupt_after(
    conn: &Connection,
    timeout: Duration,
    cancel: Arc<AtomicBool>,
) -> Result<std::sync::mpsc::Sender<()>> {
    // Cover registry initialization and both roundtrips as well as frame dispatch.
    // Shutdown interrupts reads on this dedicated connection only.
    let socket = std::os::unix::net::UnixStream::from(conn.as_fd().try_clone_to_owned()?);
    let (keep_alive, finished) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("droppy-screencopy-timeout".into())
        .spawn(move || {
            let deadline = Instant::now() + timeout;
            while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20));
                if !matches!(
                    finished.recv_timeout(wait),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
            let _ = socket.shutdown(std::net::Shutdown::Both);
        })?;
    Ok(keep_alive)
}

fn capture_screencopy(
    output_name: Option<&str>,
    region: Option<(i32, i32, i32, i32)>,
    max_w: u32,
    jpeg_quality: u8,
    window_label: Option<String>,
    cancel: &Arc<AtomicBool>,
) -> Result<(Screenshot, u32, u32)> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Cancelled");
    }
    let conn = Connection::connect_to_env().context("Connect Wayland for screencopy")?;
    let _guard = interrupt_after(&conn, Duration::from_secs(2), cancel.clone())?;
    let (globals, mut queue) = registry_queue_init::<ScState>(&conn)?;
    let q = queue.handle();
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=2, ())?;
    let mgr: sc_mgr::ZwlrScreencopyManagerV1 = globals.bind(&q, 3..=3, ())?;

    let mut st = ScState::default();
    globals.contents().with_list(|list| {
        for global in list {
            if global.interface == "wl_output" {
                let idx = st.outputs.len();
                let ver = global.version.min(4);
                let out: wl_output::WlOutput = globals.registry().bind(global.name, ver, &q, idx);
                st.outputs.push((out, None));
            }
        }
    });
    if st.outputs.is_empty() {
        bail!("No Wayland outputs available");
    }
    queue.roundtrip(&mut st)?;

    let target = output_name
        .and_then(|wanted| {
            st.outputs
                .iter()
                .find(|(_, n)| n.as_deref() == Some(wanted))
                .map(|(o, _)| o)
        })
        .context("Focused output unavailable")?;

    if cancel.load(Ordering::Relaxed) {
        bail!("Cancelled");
    }
    let frame = match region {
        Some((x, y, w, h)) => mgr.capture_output_region(0, target, x, y, w, h, &q, ()),
        None => mgr.capture_output(0, target, &q, ()),
    };
    while !st.buffer_done && !st.failed {
        queue.blocking_dispatch(&mut st)?;
    }
    if st.failed {
        frame.destroy();
        bail!("Screencopy rejected by compositor");
    }
    let fmt = st.format.context("Unsupported screencopy SHM format")?;
    validate_shm(st.width, st.height, st.stride)?;
    let size = (st.stride as usize)
        .checked_mul(st.height as usize)
        .context("Screencopy buffer overflow")?;
    if size == 0 || size > 64 * 1024 * 1024 {
        frame.destroy();
        bail!("Invalid screencopy dimensions");
    }

    let fd = memfd_create(
        "droppy-shot",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    ftruncate(&fd, size as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW)?;
    struct ZeroizeMmap(memmap2::MmapMut);
    impl Drop for ZeroizeMmap {
        fn drop(&mut self) {
            self.0[..].zeroize();
        }
    }
    // SAFETY: private, sealed, fixed-size memfd written by compositor before Ready event.
    let map = ZeroizeMmap(unsafe { memmap2::MmapMut::map_mut(&fd)? });
    let pool = shm.create_pool(fd.as_fd(), size as i32, &q, ());
    let buffer = pool.create_buffer(
        0,
        st.width as i32,
        st.height as i32,
        st.stride as i32,
        fmt,
        &q,
        (),
    );
    pool.destroy();
    frame.copy(&buffer);
    let dispatch = (|| -> Result<()> {
        while !st.ready && !st.failed {
            queue.blocking_dispatch(&mut st)?;
        }
        Ok(())
    })();
    let result = match dispatch {
        Err(e) => Err(e),
        Ok(()) if st.failed => Err(anyhow::anyhow!("Screencopy copy failed")),
        Ok(()) => {
            let bgr = matches!(fmt, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
            let (scaled, dw, dh) = shm_to_rgb_scaled(
                &map.0,
                st.width as usize,
                st.height as usize,
                st.stride as usize,
                bgr,
                st.y_invert,
                max_w as usize,
            );
            encode_jpeg_with_thumb(&scaled, dw, dh, jpeg_quality, window_label)
                .map(|shot| (shot, st.width, st.height))
        }
    };
    buffer.destroy();
    frame.destroy();
    for (out, _) in st.outputs {
        out.release();
    }
    let _ = queue.flush();
    drop(map);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_compaction_reuses_allocation_and_ignores_frame_padding() {
        let mut pixels = vec![1, 2, 3, 0, 4, 5, 6, 255, 7, 8, 9, 72, 42, 42];
        let allocation = pixels.as_ptr();
        compact_rgba(&mut pixels, 12);
        assert_eq!(pixels.as_ptr(), allocation);
        assert_eq!(pixels, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn stalled_wayland_connection_is_interrupted() {
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let _guard = interrupt_after(&conn, Duration::from_millis(50), Default::default()).unwrap();
        let (done, wait) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(3));
            drop(server);
        });
        let start = Instant::now();
        assert!(registry_queue_init::<ScState>(&conn).is_err());
        drop(done);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn cancellation_interrupts_dedicated_socket() {
        use std::io::Read;
        let (client, mut server) = std::os::unix::net::UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let conn = Connection::from_socket(client).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let _guard = interrupt_after(&conn, Duration::from_secs(10), cancel.clone()).unwrap();
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn monitor_local_region_clamps_to_monitor_bounds() {
        // Normal window inside monitor.
        assert_eq!(
            monitor_local_region((100, 50, 800, 600), (0, 0), Some((1920, 1080))),
            Some((100, 50, 800, 600))
        );
        // Window spanning right and bottom edges gets clamped.
        assert_eq!(
            monitor_local_region((1500, 800, 800, 500), (0, 0), Some((1920, 1080))),
            Some((1500, 800, 420, 280))
        );
        // Window spanning all four edges clamps to the full monitor.
        assert_eq!(
            monitor_local_region((-100, -50, 2200, 1300), (0, 0), Some((1920, 1080))),
            Some((0, 0, 1920, 1080))
        );
        // Window completely past right or bottom edge returns None.
        assert_eq!(
            monitor_local_region((1920, 0, 200, 200), (0, 0), Some((1920, 1080))),
            None
        );
        assert_eq!(
            monitor_local_region((0, 1200, 200, 200), (0, 0), Some((1920, 1080))),
            None
        );
        // Negative monitor origin.
        assert_eq!(
            monitor_local_region((-2000, -150, 2100, 1200), (-1920, -100), Some((1920, 1080))),
            Some((0, 0, 1920, 1080))
        );
        assert_eq!(
            monitor_local_region((-500, 0, 800, 400), (-1920, 0), Some((1920, 1080))),
            Some((1420, 0, 500, 400))
        );
        // Fractional scale (1.25): 2560x1440 -> 2048x1152 logical.
        let scaled: privacy::HyprMonitor = serde_json::from_str(
            r#"{"name":"DP-1","x":0,"y":0,"width":2560,"height":1440,"scale":1.25,"transform":0,"focused":true}"#,
        )
        .unwrap();
        assert_eq!(scaled.logical_size(), Some((2048, 1152)));
        assert_eq!(
            monitor_local_region(
                (1800, 1000, 500, 400),
                (scaled.x, scaled.y),
                scaled.logical_size(),
            ),
            Some((1800, 1000, 248, 152))
        );
        // Rotated monitor (transform = 1): 1920x1080 -> 1080x1920 logical.
        let rotated: privacy::HyprMonitor = serde_json::from_str(
            r#"{"name":"DP-2","x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":1,"focused":true}"#,
        )
        .unwrap();
        assert_eq!(rotated.logical_size(), Some((1080, 1920)));
        assert_eq!(
            monitor_local_region(
                (900, 1500, 400, 600),
                (rotated.x, rotated.y),
                rotated.logical_size(),
            ),
            Some((900, 1500, 180, 420))
        );
        // Odd negative transform also swaps; even transform does not.
        let rotated_neg: privacy::HyprMonitor = serde_json::from_str(
            r#"{"name":"DP-3","x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":-1,"focused":true}"#,
        )
        .unwrap();
        assert_eq!(rotated_neg.logical_size(), Some((1080, 1920)));
        let flipped: privacy::HyprMonitor = serde_json::from_str(
            r#"{"name":"DP-4","x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":2,"focused":true}"#,
        )
        .unwrap();
        assert_eq!(flipped.logical_size(), Some((1920, 1080)));
        // monitor_size = None preserves unclamped right/bottom behavior.
        assert_eq!(
            monitor_local_region((1500, 800, 800, 500), (0, 0), None),
            Some((1500, 800, 800, 500))
        );
        // Partial monitor JSON without size defaults cleanly to None.
        let partial: privacy::HyprMonitor =
            serde_json::from_str(r#"{"name":"DP-5","x":0,"y":0,"focused":true}"#).unwrap();
        assert_eq!(partial.logical_size(), None);
        // Non-positive or non-finite scale falls back to 1.0.
        let zero_scale: privacy::HyprMonitor = serde_json::from_str(
            r#"{"name":"DP-6","x":0,"y":0,"width":1920,"height":1080,"scale":0.0,"focused":true}"#,
        )
        .unwrap();
        assert_eq!(zero_scale.logical_size(), Some((1920, 1080)));
        // Non-positive monitor_size passed directly returns None.
        assert_eq!(
            monitor_local_region((0, 0, 100, 100), (0, 0), Some((0, 1080))),
            None
        );
        // DRP-081: clamped_global_region keeps grim fallback inside the focused monitor.
        assert_eq!(
            clamped_global_region((1800, 100, 400, 500), (0, 0), Some((1920, 1080))),
            Some((1800, 100, 120, 500))
        );
        assert_eq!(
            clamped_global_region((-2000, -50, 400, 300), (-1920, 0), Some((1920, 1080))),
            Some((-1920, 0, 320, 250))
        );
        assert_eq!(
            clamped_global_region((2000, 0, 400, 300), (0, 0), Some((1920, 1080))),
            None
        );
    }
}
