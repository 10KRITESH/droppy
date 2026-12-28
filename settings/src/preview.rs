//! Only the sibling overlay knows how to render chat. It receives appearance
//! data on stdin and returns a single synthetic PNG, never a screen capture.
use crate::{
    config::{Appearance, ProviderConfig},
    wallpaper::preview_bg,
};
use anyhow::{Context, Result, bail, ensure};
use gpui_kit::RenderImage;
use image::{Frame, RgbaImage, imageops};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const MAX_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
const MAX_STATUS_BYTES: usize = 4096;
const MAX_MODELS_BYTES: usize = 64 * 1024;
const MAX_TEST_BYTES: usize = 8 * 1024;
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_TIMEOUT: Duration = Duration::from_secs(1);
const OLLAMA_MODELS_TIMEOUT: Duration = Duration::from_secs(5);
const TEST_PROVIDER_TIMEOUT: Duration = Duration::from_secs(8);
const KEYRING_TIMEOUT: Duration = Duration::from_secs(3);

pub fn overlay() -> Result<Command> {
    let path = std::env::current_exe()?.with_file_name("toggle");
    Ok(Command::new(path))
}

pub(crate) fn run_overlay(
    args: &[&str],
    stdin_data: Option<&[u8]>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut cmd = overlay()?;
    cmd.args(args)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .context("Install toggle beside dropy-settings")?;
    if let Some(data) = stdin_data
        && let Err(err) = child
            .stdin
            .take()
            .context("Overlay stdin unavailable")?
            .write_all(data)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err.into());
    }
    let stdout = child.stdout.take().context("Overlay stdout unavailable")?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        stdout.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
        Ok::<_, std::io::Error>(buf)
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                bail!("Overlay command timed out");
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(err.into());
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Overlay reader panicked"))??;
    ensure!(bytes.len() <= max_bytes, "Overlay response too large");
    ensure!(
        status.success(),
        "Update the local Dropy launcher to enable this action"
    );
    Ok(bytes)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlayStatus {
    pub running: bool,
    pub auto_approve: bool,
    pub waiting: bool,
    pub active_grants: usize,
    pub model: Option<String>,
}

pub fn overlay_status() -> OverlayStatus {
    let Ok(bytes) = run_overlay(&["--status"], None, MAX_STATUS_BYTES, STATUS_TIMEOUT) else {
        return OverlayStatus::default();
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return OverlayStatus::default();
    };
    if v.get("status").and_then(serde_json::Value::as_str) != Some("running") {
        return OverlayStatus::default();
    }
    let model = v
        .get("model")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    OverlayStatus {
        running: true,
        auto_approve: v
            .get("auto_approve")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        waiting: v
            .get("waiting")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        active_grants: v
            .get("active_grants")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0),
        model,
    }
}

pub fn revoke_grants() -> Result<()> {
    run_overlay(&["--revoke-grants"], None, MAX_STATUS_BYTES, STATUS_TIMEOUT)?;
    Ok(())
}

pub fn cancel_task() -> Result<()> {
    run_overlay(&["--cancel-task"], None, MAX_STATUS_BYTES, STATUS_TIMEOUT)?;
    Ok(())
}

pub fn open_overlay() -> Result<()> {
    overlay()?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Install toggle beside dropy-settings")?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct ActionResult {
    ok: bool,
    #[serde(default)]
    message: String,
}

#[derive(serde::Deserialize)]
struct KeyStatusResult {
    configured: bool,
}

#[derive(serde::Serialize)]
struct KeyNameReq<'a> {
    key_name: &'a str,
}

#[derive(serde::Serialize)]
struct KeyStoreReq<'a> {
    key_name: &'a str,
    secret: &'a str,
}

fn zero_bytes(buf: &mut [u8]) {
    buf.fill(0);
    std::hint::black_box(buf);
}

#[derive(serde::Deserialize)]
struct OllamaModelsResult {
    ok: bool,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    message: String,
}

fn parse_ollama_models(bytes: &[u8]) -> Result<Vec<String>> {
    let res = serde_json::from_slice::<OllamaModelsResult>(bytes)
        .context("Invalid model list response from toggle")?;
    ensure!(
        res.ok,
        "{}",
        if res.message.is_empty() {
            "Could not list Ollama models"
        } else {
            &res.message
        }
    );
    Ok(res.models)
}

pub fn ollama_models(endpoint: Option<&str>) -> Result<Vec<String>> {
    let input = serde_json::to_vec(&endpoint.unwrap_or(""))?;
    let bytes = run_overlay(
        &["--ollama-models"],
        Some(&input),
        MAX_MODELS_BYTES,
        OLLAMA_MODELS_TIMEOUT,
    )?;
    parse_ollama_models(&bytes)
}

pub fn test_provider(provider: &ProviderConfig) -> Result<(bool, String)> {
    let input = serde_json::to_vec(provider)?;
    let bytes = run_overlay(
        &["--test-provider"],
        Some(&input),
        MAX_TEST_BYTES,
        TEST_PROVIDER_TIMEOUT,
    )?;
    let res = serde_json::from_slice::<ActionResult>(&bytes)
        .context("Invalid provider test response from toggle")?;
    Ok((res.ok, res.message))
}

pub fn key_status(key_name: &str) -> Result<bool> {
    let input = serde_json::to_vec(&KeyNameReq { key_name })?;
    let bytes = run_overlay(
        &["--key-status"],
        Some(&input),
        MAX_STATUS_BYTES,
        KEYRING_TIMEOUT,
    )?;
    let res = serde_json::from_slice::<KeyStatusResult>(&bytes)
        .context("Invalid key status response from toggle")?;
    Ok(res.configured)
}

pub fn key_store(key_name: &str, secret: &str) -> Result<(bool, String)> {
    let mut input = serde_json::to_vec(&KeyStoreReq { key_name, secret })?;
    let result = run_overlay(
        &["--key-store"],
        Some(&input),
        MAX_STATUS_BYTES,
        KEYRING_TIMEOUT,
    );
    zero_bytes(&mut input);
    let bytes = result?;
    let res = serde_json::from_slice::<ActionResult>(&bytes)
        .context("Invalid key store response from toggle")?;
    Ok((res.ok, res.message))
}

pub fn key_clear(key_name: &str) -> Result<(bool, String)> {
    let input = serde_json::to_vec(&KeyNameReq { key_name })?;
    let bytes = run_overlay(
        &["--key-clear"],
        Some(&input),
        MAX_STATUS_BYTES,
        KEYRING_TIMEOUT,
    )?;
    let res = serde_json::from_slice::<ActionResult>(&bytes)
        .context("Invalid key clear response from toggle")?;
    Ok((res.ok, res.message))
}

pub fn texture(mut rgba: RgbaImage) -> Arc<RenderImage> {
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(rgba)]))
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub appearance: Option<Appearance>,
    pub expanded: bool,
    pub wallpaper: usize,
}

impl Request {
    pub fn render(&self) -> Result<Arc<RenderImage>> {
        let input = serde_json::to_vec(&(&self.appearance, self.expanded))?;
        let bytes = run_overlay(
            &["--settings-preview"],
            Some(&input),
            MAX_PREVIEW_BYTES,
            PREVIEW_TIMEOUT,
        )?;
        let layer =
            image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.into_rgba8();
        let bg = preview_bg(self.wallpaper);
        let blur = self.appearance.as_ref().map_or(0, |a| a.blur);
        Ok(texture(composite(bg, &layer, blur)))
    }
}

fn composite(bg: &RgbaImage, layer: &RgbaImage, blur: u8) -> RgbaImage {
    let mut result = bg.clone();
    let x = (i64::from(bg.width()) - i64::from(layer.width())) / 2;
    let y = (i64::from(bg.height()) - i64::from(layer.height())) / 2;
    if blur > 0 {
        let blurred = imageops::fast_blur(bg, blur as f32);
        for (i, j, pixel) in layer.enumerate_pixels() {
            // Exclude the soft shadow from the simulated compositor blur.
            if pixel[3] > 80
                && let (Ok(u), Ok(v)) = (u32::try_from(i as i64 + x), u32::try_from(j as i64 + y))
                && let Some(dst) = result.get_pixel_mut_checked(u, v)
            {
                *dst = blurred[(u, v)];
            }
        }
    }
    imageops::overlay(&mut result, layer, x, y);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallpaper::wallpaper;

    #[test]
    fn parses_ollama_models_envelope() {
        let ok = parse_ollama_models(br#"{"ok":true,"models":["qwen3:4b-instruct"]}"#).unwrap();
        assert_eq!(ok, vec!["qwen3:4b-instruct"]);
        let err = parse_ollama_models(br#"{"ok":false,"models":[],"message":"offline"}"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("offline"));
    }

    #[test]
    fn blur_stays_inside_overlay() {
        let bg = wallpaper(2, 120, 80);
        let layer = RgbaImage::from_pixel(48, 36, image::Rgba([0, 0, 0, 128]));
        let sharp = composite(&bg, &layer, 0);
        let soft = composite(&bg, &layer, 10);
        assert_ne!(sharp, soft);
        for (x, y, pixel) in soft.enumerate_pixels() {
            if !(36..84).contains(&x) || !(22..58).contains(&y) {
                assert_eq!(pixel, &bg[(x, y)]);
            }
        }
    }
}
