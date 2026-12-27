// In-memory screenshot capture: native zwlr_screencopy_manager_v1 first,
// with automatic grim fallback (and slurp for interactive region capture).
// Never writes screenshots to disk; respects config.ignore_windows privacy list.
use crate::config::{Config, ScreenMode};
use anyhow::{Context, Result, bail};
use base64::Engine;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use serde::Deserialize;
use std::{
    io::{self, Read},
    os::{fd::AsFd, unix::process::CommandExt},
    process::{Command, Stdio},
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

pub const THUMB_W: usize = 36;
pub const THUMB_H: usize = 22;
const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
const CMD_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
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

#[derive(Default, Deserialize)]
#[serde(default)]
struct ActiveWindow {
    class: String,
    title: String,
    at: Option<[i32; 2]>,
    size: Option<[i32; 2]>,
}

fn read_cmd_bounded(mut cmd: Command, limit: usize, timeout: Duration) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let mut stdout = child.stdout.take().context("Missing command stdout")?;
    let _ = rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK);
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let deadline = Instant::now() + timeout;
    loop {
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if data.len().saturating_add(n) > limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("Capture output exceeded limit");
                }
                data.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("Capture timed out");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("Command exited with {status}");
    }
    Ok(data)
}

fn active_window() -> Option<ActiveWindow> {
    let mut cmd = Command::new("hyprctl");
    cmd.args(["activewindow", "-j"]);
    let bytes = read_cmd_bounded(cmd, 64 * 1024, Duration::from_millis(300)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn window_label(win: &ActiveWindow) -> Option<String> {
    let class = win.class.trim();
    let title = win.title.trim();
    if class.is_empty() && title.is_empty() {
        return None;
    }
    let raw = if !class.is_empty() && !title.is_empty() {
        format!("{class} — {title}")
    } else if !class.is_empty() {
        class.to_owned()
    } else {
        title.to_owned()
    };
    let end = raw.floor_char_boundary(raw.len().min(160));
    Some(raw[..end].to_owned())
}

pub fn capture_sync(req: CaptureRequest, config: &Config) -> CaptureOutcome {
    let started = Instant::now();
    let win = active_window();
    if let Some(ref w) = win
        && !matches!(req, CaptureRequest::Region)
        && config.is_ignored_window(&w.class, &w.title)
    {
        crate::log::line("capture: skipped private window");
        return CaptureOutcome::SkippedPrivate;
    }
    let label = win.as_ref().and_then(window_label);
    let region_geom = match req {
        CaptureRequest::Region => match select_region() {
            Ok(Some(g)) => Some(g),
            Ok(None) => return CaptureOutcome::Cancelled,
            Err(e) => return CaptureOutcome::Failed(format!("{e:#}")),
        },
        CaptureRequest::Window => win.as_ref().and_then(|w| {
            let [x, y] = w.at?;
            let [rw, rh] = w.size?;
            (rw > 0 && rh > 0).then_some((x, y, rw, rh))
        }),
        CaptureRequest::Full => None,
    };

    let raw = if matches!(req, CaptureRequest::Region) {
        let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
        capture_grim(g.as_deref())
    } else {
        capture_screencopy(region_geom).or_else(|e| {
            crate::log::line(&format!("capture: screencopy fallback to grim: {e:#}"));
            let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
            capture_grim(g.as_deref())
        })
    };

    match raw {
        Ok((rgb, w, h)) => match encode_screenshot(&rgb, w, h, config.max_image_width, label) {
            Ok(shot) => {
                crate::log::line(&format!(
                    "capture: ok ({w}x{h} -> {} B b64) in {}ms",
                    shot.jpeg_b64.len(),
                    started.elapsed().as_millis()
                ));
                CaptureOutcome::Ready(shot)
            }
            Err(e) => {
                crate::log::line(&format!("capture: encode failed: {e:#}"));
                CaptureOutcome::Failed(format!("{e:#}"))
            }
        },
        Err(e) => {
            crate::log::line(&format!("capture: failed: {e:#}"));
            CaptureOutcome::Failed(format!("{e:#}"))
        }
    }
}

fn select_region() -> Result<Option<(i32, i32, i32, i32)>> {
    let mut cmd = Command::new("slurp");
    cmd.args(["-f", "%x,%y %wx%h"]);
    let out = match read_cmd_bounded(cmd, 1024, Duration::from_secs(60)) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(None),
    };
    let text = String::from_utf8_lossy(&out);
    let mut parts = text.trim().split(' ');
    let (Some(pos), Some(size)) = (parts.next(), parts.next()) else {
        return Ok(None);
    };
    let Some((x, y)) = pos.split_once(',') else {
        return Ok(None);
    };
    let Some((w, h)) = size.split_once('x') else {
        return Ok(None);
    };
    let parsed = (
        x.parse::<i32>()?,
        y.parse::<i32>()?,
        w.parse::<i32>()?,
        h.parse::<i32>()?,
    );
    Ok((parsed.2 > 0 && parsed.3 > 0).then_some(parsed))
}

fn capture_grim(geometry: Option<&str>) -> Result<(Vec<u8>, u32, u32)> {
    let mut cmd = Command::new("grim");
    if let Some(g) = geometry {
        cmd.args(["-g", g]);
    }
    cmd.arg("-");
    let png_bytes = read_cmd_bounded(cmd, MAX_PNG_BYTES, CMD_TIMEOUT).context("grim failed")?;
    let mut decoder = png::Decoder::new(io::Cursor::new(&png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().context("Decode grim PNG")?;
    let buf_size = reader
        .output_buffer_size()
        .context("PNG output size missing")?;
    let mut buf = vec![0u8; buf_size];
    let info = reader.next_frame(&mut buf).context("Read PNG frame")?;
    let pixels = &buf[..info.buffer_size()];
    let rgb = match info.color_type {
        png::ColorType::Rgb => pixels.to_vec(),
        png::ColorType::Rgba => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g]).collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0]])
            .collect(),
        _ => bail!("Unsupported PNG color type"),
    };
    Ok((rgb, info.width, info.height))
}

// --- Native zwlr_screencopy_manager_v1 backend ---

#[derive(Default)]
struct ScState {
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
delegate_noop!(ScState: ignore wl_output::WlOutput);
delegate_noop!(ScState: ignore sc_mgr::ZwlrScreencopyManagerV1);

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

fn capture_screencopy(region: Option<(i32, i32, i32, i32)>) -> Result<(Vec<u8>, u32, u32)> {
    let conn = Connection::connect_to_env().context("Connect Wayland for screencopy")?;
    let (globals, mut queue) = registry_queue_init::<ScState>(&conn)?;
    let q = queue.handle();
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=2, ())?;
    let output: wl_output::WlOutput = globals.bind(&q, 1..=4, ())?;
    let mgr: sc_mgr::ZwlrScreencopyManagerV1 = globals.bind(&q, 1..=3, ())?;

    let frame = match region {
        Some((x, y, w, h)) => mgr.capture_output_region(0, &output, x, y, w, h, &q, ()),
        None => mgr.capture_output(0, &output, &q, ()),
    };
    let mut st = ScState::default();
    while !st.buffer_done && !st.failed {
        queue.blocking_dispatch(&mut st)?;
    }
    if st.failed {
        frame.destroy();
        bail!("Screencopy rejected by compositor");
    }
    let fmt = st.format.context("Unsupported screencopy SHM format")?;
    let size = (st.stride as usize)
        .checked_mul(st.height as usize)
        .context("Screencopy buffer overflow")?;
    if size == 0 || size > 64 * 1024 * 1024 {
        frame.destroy();
        bail!("Invalid screencopy dimensions");
    }

    let fd = memfd_create(
        "handy-shot",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?;
    ftruncate(&fd, size as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW)?;
    // SAFETY: private, sealed, fixed-size memfd written by compositor before Ready event.
    let map = unsafe { memmap2::Mmap::map(&fd)? };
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
    while !st.ready && !st.failed {
        queue.blocking_dispatch(&mut st)?;
    }
    let result = if st.failed {
        Err(anyhow::anyhow!("Screencopy copy failed"))
    } else {
        let w = st.width as usize;
        let h = st.height as usize;
        let stride = st.stride as usize;
        let bgr = matches!(fmt, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row_idx in 0..h {
            let src_y = if st.y_invert {
                h - 1 - row_idx
            } else {
                row_idx
            };
            let row = &map[src_y * stride..src_y * stride + w * 4];
            for px in row.as_chunks::<4>().0 {
                if bgr {
                    rgb.extend_from_slice(&[px[2], px[1], px[0]]);
                } else {
                    rgb.extend_from_slice(&[px[0], px[1], px[2]]);
                }
            }
        }
        Ok((rgb, st.width, st.height))
    };
    buffer.destroy();
    frame.destroy();
    let _ = queue.flush();
    result
}

// --- Fast box/bilinear downscale + JPEG q80 + thumbnail ---

fn downscale_rgb(src: &[u8], sw: u32, sh: u32, max_w: u32) -> (Vec<u8>, u32, u32) {
    if sw <= max_w || sw == 0 || sh == 0 {
        return (src.to_vec(), sw, sh);
    }
    let dw = max_w;
    let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
    (
        resample_rgb(src, sw as usize, sh as usize, dw as usize, dh as usize),
        dw,
        dh,
    )
}

fn resample_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut dst = Vec::with_capacity(dw * dh * 3);
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);
            let mut r = 0u64;
            let mut g = 0u64;
            let mut b = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row = sy * sw * 3;
                for sx in x0..x1 {
                    let i = row + sx * 3;
                    r += src[i] as u64;
                    g += src[i + 1] as u64;
                    b += src[i + 2] as u64;
                    count += 1;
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

fn encode_screenshot(
    rgb: &[u8],
    sw: u32,
    sh: u32,
    max_w: u32,
    window_label: Option<String>,
) -> Result<Screenshot> {
    let (scaled, dw, dh) = downscale_rgb(rgb, sw, sh, max_w);
    let thumb = make_thumbnail(&scaled, dw, dh);
    let mut jpeg = Vec::with_capacity(128 * 1024);
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, 80);
    encoder
        .encode(&scaled, dw as u16, dh as u16, jpeg_encoder::ColorType::Rgb)
        .context("Encode screenshot JPEG")?;
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(Screenshot {
        jpeg_b64,
        window_label,
        thumb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_and_encodes_jpeg_with_thumbnail() {
        let sw = 640u32;
        let sh = 360u32;
        let rgb = vec![120u8; (sw * sh * 3) as usize];
        let shot = encode_screenshot(&rgb, sw, sh, 320, Some("kitty — bash".into())).unwrap();
        assert!(!shot.jpeg_b64.is_empty());
        assert_eq!(shot.thumb.len(), THUMB_W * THUMB_H * 4);
        assert_eq!(shot.window_label.as_deref(), Some("kitty — bash"));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&shot.jpeg_b64)
            .unwrap();
        assert_eq!(&decoded[..2], &[0xFF, 0xD8]); // JPEG SOI marker
    }
}
