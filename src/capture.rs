// In-memory screenshot capture: native zwlr_screencopy_manager_v1 first
// (matching the focused monitor on multi-monitor setups), with automatic grim
// fallback and slurp for interactive region capture. Never writes to disk.
use crate::config::{Config, ScreenMode};
use anyhow::{Context, Result, bail};
use base64::Engine;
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

mod privacy;
use privacy::{checked_desktop, window_label};

pub fn capture_sync(
    req: CaptureRequest,
    config: &Config,
    cancel: &Arc<AtomicBool>,
) -> CaptureOutcome {
    if cancel.load(Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    let started = Instant::now();
    // A manually selected region is an explicit opt-in, without window metadata.
    let desktop = if matches!(req, CaptureRequest::Region) {
        None
    } else {
        let Some(snapshot) = checked_desktop(config) else {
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

    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    let encoded = if matches!(req, CaptureRequest::Region) {
        let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
        capture_grim(g.as_deref(), None, cancel).and_then(|(rgb, w, h)| {
            encode_from_rgb(&rgb, w, h, config.max_image_width, label.clone())
        })
    } else {
        let local_region = region_geom.map(|(x, y, w, h)| match monitor.as_ref() {
            Some(m) => (x.saturating_sub(m.x), y.saturating_sub(m.y), w, h),
            None => (x, y, w, h),
        });
        capture_screencopy(
            monitor.as_ref().map(|m| m.name.as_str()),
            local_region,
            config.max_image_width,
            label.clone(),
            cancel,
        )
        .or_else(|e| {
            if cancel.load(Ordering::Relaxed) {
                bail!("Cancelled");
            }
            crate::log::line(&format!("capture: screencopy fallback to grim: {e:#}"));
            let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
            let out_name = if g.is_none() {
                monitor.as_ref().map(|m| m.name.as_str())
            } else {
                None
            };
            capture_grim(g.as_deref(), out_name, cancel)
                .and_then(|(rgb, w, h)| encode_from_rgb(&rgb, w, h, config.max_image_width, label))
        })
    };

    if cancel.load(Ordering::Relaxed) {
        return CaptureOutcome::Cancelled;
    }
    match encoded {
        Ok((shot, sw, sh)) => {
            if desktop.is_some() && checked_desktop(config) != desktop {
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

fn select_region(cancel: &std::sync::atomic::AtomicBool) -> Result<Option<(i32, i32, i32, i32)>> {
    let mut cmd = Command::new("slurp");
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

fn capture_grim(
    geometry: Option<&str>,
    output: Option<&str>,
    cancel: &AtomicBool,
) -> Result<(Zeroizing<Vec<u8>>, u32, u32)> {
    let mut cmd = Command::new("grim");
    if let Some(g) = geometry {
        cmd.args(["-g", g]);
    } else if let Some(o) = output {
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
    let pixels = &buf[..info.buffer_size()];
    let mut rgb = Zeroizing::new(Vec::new());
    match info.color_type {
        png::ColorType::Rgb => {
            buf.truncate(info.buffer_size());
            return Ok((buf, info.width, info.height));
        }
        png::ColorType::Rgba => {
            rgb.reserve_exact((pixels.len() / 4) * 3);
            for p in pixels.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[p[0], p[1], p[2]]);
            }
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
        .name("dropy-screencopy-timeout".into())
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
        "dropy-shot",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    ftruncate(&fd, size as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW)?;
    // SAFETY: private, sealed, fixed-size memfd written by compositor before Ready event.
    let mut map = unsafe { memmap2::MmapMut::map_mut(&fd)? };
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
                &map,
                st.width as usize,
                st.height as usize,
                st.stride as usize,
                bgr,
                st.y_invert,
                max_w as usize,
            );
            encode_jpeg_with_thumb(&scaled, dw, dh, window_label)
                .map(|shot| (shot, st.width, st.height))
        }
    };
    map[..].zeroize();
    buffer.destroy();
    frame.destroy();
    for (out, _) in st.outputs {
        out.release();
    }
    let _ = queue.flush();
    result
}

// --- Direct SHM → scaled RGB + fast box resampling + JPEG q80 + thumbnail ---

fn validate_dimensions(w: u32, h: u32) -> Result<()> {
    if w == 0
        || h == 0
        || w > u16::MAX as u32
        || h > u16::MAX as u32
        || u64::from(w) * u64::from(h) > 16 * 1024 * 1024
    {
        bail!("Invalid image dimensions");
    }
    Ok(())
}

fn validate_shm(w: u32, h: u32, stride: u32) -> Result<()> {
    validate_dimensions(w, h)?;
    if stride < w * 4 || stride > i32::MAX as u32 {
        bail!("Invalid screencopy stride");
    }
    Ok(())
}

fn span_table(src_len: usize, dst_len: usize) -> Vec<(usize, usize)> {
    (0..dst_len)
        .map(|d| {
            let s0 = d * src_len / dst_len;
            let s1 = ((d + 1) * src_len / dst_len).max(s0 + 1).min(src_len);
            (s0, s1)
        })
        .collect()
}

fn shm_to_rgb_scaled(
    map: &[u8],
    sw: usize,
    sh: usize,
    stride: usize,
    bgr: bool,
    y_invert: bool,
    max_w: usize,
) -> (Zeroizing<Vec<u8>>, u32, u32) {
    let (dw, dh) = if sw > max_w && sw > 0 && sh > 0 {
        (
            max_w,
            ((sh as u64 * max_w as u64) / sw as u64).max(1) as usize,
        )
    } else {
        (sw, sh)
    };
    let (ri, gi, bi) = if bgr { (2, 1, 0) } else { (0, 1, 2) };
    if dw == sw && dh == sh {
        let mut rgb = Zeroizing::new(Vec::with_capacity(sw * sh * 3));
        for dy in 0..sh {
            let sy = if y_invert { sh - 1 - dy } else { dy };
            let row = &map[sy * stride..sy * stride + sw * 4];
            for px in row.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[ri], px[gi], px[bi]]);
            }
        }
        return (rgb, dw as u32, dh as u32);
    }

    let dst = box_filter(sw, sh, dw, dh, |x, y| {
        let sy = if y_invert { sh - 1 - y } else { y };
        let i = sy * stride + x * 4;
        [map[i + ri], map[i + gi], map[i + bi]]
    });
    (dst, dw as u32, dh as u32)
}

fn resample_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Zeroizing<Vec<u8>> {
    box_filter(sw, sh, dw, dh, |x, y| {
        let i = (y * sw + x) * 3;
        [src[i], src[i + 1], src[i + 2]]
    })
}

fn box_filter(
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    pixel: impl Fn(usize, usize) -> [u8; 3],
) -> Zeroizing<Vec<u8>> {
    let x_spans = span_table(sw, dw);
    let y_spans = span_table(sh, dh);
    let mut dst = Zeroizing::new(Vec::with_capacity(dw * dh * 3));
    for &(y0, y1) in &y_spans {
        let rows_n = (y1 - y0) as u32;
        for &(x0, x1) in &x_spans {
            let count = rows_n * (x1 - x0) as u32;
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let [red, green, blue] = pixel(sx, sy);
                    r += u32::from(red);
                    g += u32::from(green);
                    b += u32::from(blue);
                }
            }
            dst.push((r / count) as u8);
            dst.push((g / count) as u8);
            dst.push((b / count) as u8);
        }
    }
    dst
}

fn make_thumbnail(rgb: &[u8], sw: u32, sh: u32) -> Box<[u8]> {
    let small = resample_rgb(rgb, sw as usize, sh as usize, THUMB_W, THUMB_H);
    let mut rgba = Vec::with_capacity(THUMB_W * THUMB_H * 4);
    for p in small.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    rgba.into_boxed_slice()
}

fn encode_jpeg_with_thumb(
    scaled: &[u8],
    dw: u32,
    dh: u32,
    window_label: Option<String>,
) -> Result<Screenshot> {
    validate_dimensions(dw, dh)?;
    if scaled.len() != dw as usize * dh as usize * 3 {
        bail!("Invalid JPEG input");
    }
    let thumb = make_thumbnail(scaled, dw, dh);
    struct ZeroizingWriter(Zeroizing<Vec<u8>>);
    impl io::Write for ZeroizingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let needed = self.0.len().saturating_add(bytes.len());
            if !crate::agy::grow_zeroized(&mut self.0, needed, 64 * 1024 * 1024) {
                return Err(io::Error::other("Encoded JPEG too large"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = ZeroizingWriter(Zeroizing::new(Vec::with_capacity(128 * 1024)));
    let encoder = jpeg_encoder::Encoder::new(&mut writer, 80);
    encoder
        .encode(
            scaled,
            dw.try_into()?,
            dh.try_into()?,
            jpeg_encoder::ColorType::Rgb,
        )
        .context("Encode screenshot JPEG")?;
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(writer.0.as_slice());
    Ok(Screenshot {
        jpeg_b64,
        window_label,
        thumb,
    })
}

fn encode_from_rgb(
    rgb: &[u8],
    sw: u32,
    sh: u32,
    max_w: u32,
    window_label: Option<String>,
) -> Result<(Screenshot, u32, u32)> {
    validate_dimensions(sw, sh)?;
    if max_w == 0 || rgb.len() != sw as usize * sh as usize * 3 {
        bail!("Invalid RGB input");
    }
    let (scaled, dw, dh) = if sw > max_w {
        let dw = max_w;
        let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
        (
            resample_rgb(rgb, sw as usize, sh as usize, dw as usize, dh as usize),
            dw,
            dh,
        )
    } else {
        return encode_jpeg_with_thumb(rgb, sw, sh, window_label).map(|shot| (shot, sw, sh));
    };
    encode_jpeg_with_thumb(&scaled, dw, dh, window_label).map(|shot| (shot, sw, sh))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn reject_invalid_buffers() {
        assert!(validate_shm(10, 10, 39).is_err());
        assert!(validate_shm(0, 1, 4).is_err());
        assert!(validate_shm(1, 65536, 4).is_err());
        assert!(encode_from_rgb(&[], 0, 0, 320, None).is_err());
        assert!(encode_from_rgb(&[], 10, 10, 320, None).is_err());
    }
    #[test]
    fn downscales_and_encodes_jpeg_with_thumbnail() {
        let sw = 640u32;
        let sh = 360u32;
        let rgb = vec![120u8; (sw * sh * 3) as usize];
        let (shot, orig_w, orig_h) =
            encode_from_rgb(&rgb, sw, sh, 320, Some("kitty — bash".into())).unwrap();
        assert_eq!((orig_w, orig_h), (640, 360));
        assert!(!shot.jpeg_b64.is_empty());
        assert_eq!(shot.thumb.len(), THUMB_W * THUMB_H * 4);
        assert_eq!(shot.window_label.as_deref(), Some("kitty — bash"));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&shot.jpeg_b64)
            .unwrap();
        assert_eq!(&decoded[..2], &[0xFF, 0xD8]); // JPEG SOI marker
    }

    #[test]
    fn shm_direct_downscale_handles_bgr_and_y_invert() {
        let (sw, sh) = (4usize, 4usize);
        let stride = sw * 4;
        let mut shm = vec![0u8; stride * sh];
        for y in 0..sh {
            for x in 0..sw {
                let i = y * stride + x * 4;
                let red = if y == 0 { 200 } else { 10 };
                // BGRX layout
                shm[i] = 30;
                shm[i + 1] = 20;
                shm[i + 2] = red;
                shm[i + 3] = 255;
            }
        }
        let (rgb, dw, dh) = shm_to_rgb_scaled(&shm, sw, sh, stride, true, true, 2);
        assert_eq!((dw, dh), (2, 2));
        // Inverted: bottom rows (red=10) move to top; top row (red=200) moves to bottom.
        assert_eq!(rgb[0], 10);
        assert_eq!(rgb[6], 105); // avg(10, 200)
        assert_eq!(rgb[7], 20);
        assert_eq!(rgb[8], 30);
    }
}
