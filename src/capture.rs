// In-memory screenshot capture: native zwlr_screencopy_manager_v1 first
// (matching the focused monitor on multi-monitor setups), with automatic grim
// fallback and slurp for interactive region capture. Never writes to disk.
use crate::config::{Config, ScreenMode};
use anyhow::{Context, Result, bail};
use base64::Engine;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use serde::Deserialize;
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

#[derive(Default, Deserialize)]
#[serde(default)]
struct HyprMonitor {
    name: String,
    x: i32,
    y: i32,
    focused: bool,
}

fn active_window() -> Option<ActiveWindow> {
    let mut cmd = Command::new("hyprctl");
    cmd.args(["activewindow", "-j"]);
    let bytes = crate::agy::run_stdout_bounded(cmd, 64 * 1024, Duration::from_millis(300)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn focused_monitor() -> Option<HyprMonitor> {
    let mut cmd = Command::new("hyprctl");
    cmd.args(["monitors", "-j"]);
    let bytes = crate::agy::run_stdout_bounded(cmd, 64 * 1024, Duration::from_millis(300)).ok()?;
    let list: Vec<HyprMonitor> = serde_json::from_slice(&bytes).ok()?;
    list.into_iter().find(|m| m.focused)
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
    let monitor = focused_monitor();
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

    let encoded = if matches!(req, CaptureRequest::Region) {
        let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
        capture_grim(g.as_deref(), None).and_then(|(rgb, w, h)| {
            encode_from_rgb(&rgb, w, h, config.max_image_width, label.clone())
        })
    } else {
        let local_region = region_geom.map(|(x, y, w, h)| match monitor.as_ref() {
            Some(m) => (x - m.x, y - m.y, w, h),
            None => (x, y, w, h),
        });
        capture_screencopy(
            monitor.as_ref().map(|m| m.name.as_str()),
            local_region,
            config.max_image_width,
            label.clone(),
        )
        .or_else(|e| {
            crate::log::line(&format!("capture: screencopy fallback to grim: {e:#}"));
            let g = region_geom.map(|(x, y, w, h)| format!("{x},{y} {w}x{h}"));
            let out_name = if g.is_none() {
                monitor.as_ref().map(|m| m.name.as_str())
            } else {
                None
            };
            capture_grim(g.as_deref(), out_name)
                .and_then(|(rgb, w, h)| encode_from_rgb(&rgb, w, h, config.max_image_width, label))
        })
    };

    match encoded {
        Ok((shot, sw, sh)) => {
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

fn select_region() -> Result<Option<(i32, i32, i32, i32)>> {
    let mut cmd = Command::new("slurp");
    cmd.args(["-f", "%x,%y %wx%h"]);
    let out = match crate::agy::run_stdout_bounded(cmd, 1024, Duration::from_secs(60)) {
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

fn capture_grim(geometry: Option<&str>, output: Option<&str>) -> Result<(Vec<u8>, u32, u32)> {
    let mut cmd = Command::new("grim");
    if let Some(g) = geometry {
        cmd.args(["-g", g]);
    } else if let Some(o) = output {
        cmd.args(["-o", o]);
    }
    cmd.arg("-");
    let png_bytes =
        crate::agy::run_stdout_bounded(cmd, MAX_PNG_BYTES, CMD_TIMEOUT).context("grim failed")?;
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

fn capture_screencopy(
    output_name: Option<&str>,
    region: Option<(i32, i32, i32, i32)>,
    max_w: u32,
    window_label: Option<String>,
) -> Result<(Screenshot, u32, u32)> {
    let conn = Connection::connect_to_env().context("Connect Wayland for screencopy")?;
    let (globals, mut queue) = registry_queue_init::<ScState>(&conn)?;
    let q = queue.handle();
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=2, ())?;
    let mgr: sc_mgr::ZwlrScreencopyManagerV1 = globals.bind(&q, 1..=3, ())?;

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
        .unwrap_or(&st.outputs[0].0);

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
    };
    buffer.destroy();
    frame.destroy();
    for (out, _) in st.outputs {
        out.release();
    }
    let _ = queue.flush();
    result
}

// --- Direct SHM → scaled RGB + fast box resampling + JPEG q80 + thumbnail ---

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
) -> (Vec<u8>, u32, u32) {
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
        let mut rgb = Vec::with_capacity(sw * sh * 3);
        for dy in 0..sh {
            let sy = if y_invert { sh - 1 - dy } else { dy };
            let row = &map[sy * stride..sy * stride + sw * 4];
            for px in row.as_chunks::<4>().0 {
                rgb.extend_from_slice(&[px[ri], px[gi], px[bi]]);
            }
        }
        return (rgb, dw as u32, dh as u32);
    }

    let x_spans = span_table(sw, dw);
    let y_spans = span_table(sh, dh);
    let mut dst = Vec::with_capacity(dw * dh * 3);
    for &(y0, y1) in &y_spans {
        let rows_n = (y1 - y0) as u32;
        for &(x0, x1) in &x_spans {
            let count = rows_n * (x1 - x0) as u32;
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for dy in y0..y1 {
                let sy = if y_invert { sh - 1 - dy } else { dy };
                let row = &map[sy * stride..];
                for sx in x0..x1 {
                    let i = sx * 4;
                    r += row[i + ri] as u32;
                    g += row[i + gi] as u32;
                    b += row[i + bi] as u32;
                }
            }
            dst.push((r / count) as u8);
            dst.push((g / count) as u8);
            dst.push((b / count) as u8);
        }
    }
    (dst, dw as u32, dh as u32)
}

fn resample_rgb(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let x_spans = span_table(sw, dw);
    let y_spans = span_table(sh, dh);
    let mut dst = Vec::with_capacity(dw * dh * 3);
    for &(y0, y1) in &y_spans {
        let rows_n = (y1 - y0) as u32;
        for &(x0, x1) in &x_spans {
            let count = rows_n * (x1 - x0) as u32;
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = sy * sw * 3;
                for sx in x0..x1 {
                    let i = row + sx * 3;
                    r += src[i] as u32;
                    g += src[i + 1] as u32;
                    b += src[i + 2] as u32;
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
    let thumb = make_thumbnail(scaled, dw, dh);
    let mut jpeg = Vec::with_capacity(128 * 1024);
    let encoder = jpeg_encoder::Encoder::new(&mut jpeg, 80);
    encoder
        .encode(scaled, dw as u16, dh as u16, jpeg_encoder::ColorType::Rgb)
        .context("Encode screenshot JPEG")?;
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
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
    let (scaled, dw, dh) = if sw > max_w && sw > 0 && sh > 0 {
        let dw = max_w;
        let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
        (
            resample_rgb(rgb, sw as usize, sh as usize, dw as usize, dh as usize),
            dw,
            dh,
        )
    } else {
        (rgb.to_vec(), sw, sh)
    };
    encode_jpeg_with_thumb(&scaled, dw, dh, window_label).map(|shot| (shot, sw, sh))
}

#[cfg(test)]
mod tests {
    use super::*;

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
