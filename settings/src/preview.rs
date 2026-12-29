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

pub(crate) fn run_overlay_raw(
    args: &[&str],
    stdin_data: Option<&[u8]>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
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
        .context("Install toggle beside droppy-settings")?;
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
    Ok((status, bytes))
}

pub(crate) fn run_overlay(
    args: &[&str],
    stdin_data: Option<&[u8]>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let (status, bytes) = run_overlay_raw(args, stdin_data, max_bytes, timeout)?;
    ensure!(
        status.success(),
        "Update the local droppy launcher to enable this action"
    );
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayState {
    Running,
    Stopped,
    #[default]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlayStatus {
    pub state: OverlayState,
    pub running: bool,
    pub auto_approve: bool,
    pub waiting: bool,
    pub active_grants: usize,
    pub provider: Option<crate::config::ProviderKind>,
    pub model: Option<String>,
}

fn parse_overlay_status(bytes: &[u8]) -> OverlayStatus {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return OverlayStatus::default();
    };
    match v.get("status").and_then(serde_json::Value::as_str) {
        Some("not_running") => {
            return OverlayStatus {
                state: OverlayState::Stopped,
                running: false,
                ..OverlayStatus::default()
            };
        }
        Some("running") => {}
        _ => return OverlayStatus::default(),
    }
    let provider = v
        .get("provider")
        .cloned()
        .and_then(|p| serde_json::from_value::<crate::config::ProviderKind>(p).ok());
    let model = v
        .get("model")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    OverlayStatus {
        state: OverlayState::Running,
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
        provider,
        model,
    }
}

pub fn overlay_status() -> OverlayStatus {
    let Ok(bytes) = run_overlay(&["--status"], None, MAX_STATUS_BYTES, STATUS_TIMEOUT) else {
        return OverlayStatus::default();
    };
    parse_overlay_status(&bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcOutcome {
    Applied,
    NotRunning,
}

fn parse_ipc_outcome(bytes: &[u8]) -> Result<IpcOutcome> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(IpcOutcome::Applied);
    }
    let v = serde_json::from_slice::<serde_json::Value>(bytes)
        .context("Invalid response from toggle")?;
    match v.get("status").and_then(serde_json::Value::as_str) {
        Some("ok") => Ok(IpcOutcome::Applied),
        Some("not_running") => Ok(IpcOutcome::NotRunning),
        Some("busy") => bail!("droppy is busy"),
        Some(other) => bail!("Unexpected response status from toggle: {other}"),
        None => bail!("Missing status in response from toggle"),
    }
}

fn run_ipc_command(arg: &str) -> Result<IpcOutcome> {
    let (status, bytes) = run_overlay_raw(&[arg], None, MAX_STATUS_BYTES, STATUS_TIMEOUT)?;
    if !status.success() {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && v.get("status").and_then(serde_json::Value::as_str) == Some("busy")
        {
            bail!("droppy is busy");
        }
        bail!("Update the local droppy launcher to enable this action");
    }
    parse_ipc_outcome(&bytes)
}

pub fn reload_overlay() -> Result<IpcOutcome> {
    run_ipc_command("--reload")
}

pub fn revoke_grants() -> Result<IpcOutcome> {
    run_ipc_command("--revoke-grants")
}

pub fn cancel_task() -> Result<IpcOutcome> {
    run_ipc_command("--cancel-task")
}

pub fn open_overlay() -> Result<()> {
    let mut child = overlay()?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Install toggle beside droppy-settings")?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Configured,
    Absent,
    Unavailable,
    Timeout,
}

#[derive(serde::Deserialize)]
struct ActionResult {
    ok: bool,
    #[serde(default)]
    message: String,
}

#[derive(serde::Deserialize)]
struct KeyStatusResult {
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    status: Option<String>,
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

fn parse_key_status(bytes: &[u8]) -> Result<KeyState> {
    let res = serde_json::from_slice::<KeyStatusResult>(bytes)
        .context("Invalid key status response from toggle")?;
    Ok(match res.status.as_deref() {
        Some("configured") => KeyState::Configured,
        Some("absent") => KeyState::Absent,
        Some("unavailable") => KeyState::Unavailable,
        Some("timeout") => KeyState::Timeout,
        Some(_) => KeyState::Unavailable,
        None => {
            if res.configured {
                KeyState::Configured
            } else {
                KeyState::Absent
            }
        }
    })
}

pub fn key_status(key_name: &str) -> Result<KeyState> {
    let input = serde_json::to_vec(&KeyNameReq { key_name })?;
    let bytes = run_overlay(
        &["--key-status"],
        Some(&input),
        MAX_STATUS_BYTES,
        KEYRING_TIMEOUT,
    )?;
    parse_key_status(&bytes)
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
    fn parses_overlay_status_provider_and_model() {
        let ollama = parse_overlay_status(
            br#"{"status":"running","provider":"ollama","model":"qwen3","waiting":false,"auto_approve":false,"active_grants":0}"#,
        );
        assert_eq!(ollama.state, OverlayState::Running);
        assert!(ollama.running);
        assert_eq!(ollama.provider, Some(crate::config::ProviderKind::Ollama));
        assert_eq!(ollama.model.as_deref(), Some("qwen3"));

        let legacy = parse_overlay_status(
            br#"{"status":"running","model":"gemini-helium-low","waiting":true,"auto_approve":false,"active_grants":1}"#,
        );
        assert_eq!(legacy.state, OverlayState::Running);
        assert!(legacy.running);
        assert_eq!(legacy.provider, None);
        assert_eq!(legacy.model.as_deref(), Some("gemini-helium-low"));

        let stopped = parse_overlay_status(br#"{"status":"not_running"}"#);
        assert_eq!(stopped.state, OverlayState::Stopped);
        assert!(!stopped.running);

        let invalid = parse_overlay_status(b"not-json");
        assert_eq!(invalid.state, OverlayState::Unknown);
        assert!(!invalid.running);

        let unknown = parse_overlay_status(br#"{"status":"unexpected"}"#);
        assert_eq!(unknown.state, OverlayState::Unknown);
        assert!(!unknown.running);
    }

    #[test]
    fn parses_ipc_outcomes() {
        assert_eq!(
            parse_ipc_outcome(br#"{"status":"ok"}"#).unwrap(),
            IpcOutcome::Applied
        );
        assert_eq!(
            parse_ipc_outcome(br#"{"status":"not_running"}"#).unwrap(),
            IpcOutcome::NotRunning
        );
        assert!(
            parse_ipc_outcome(br#"{"status":"busy"}"#)
                .unwrap_err()
                .to_string()
                .contains("busy")
        );
        assert_eq!(parse_ipc_outcome(b"").unwrap(), IpcOutcome::Applied);
        assert_eq!(parse_ipc_outcome(b"  \n").unwrap(), IpcOutcome::Applied);
        assert!(parse_ipc_outcome(b"{bad").is_err());
    }

    #[test]
    fn parses_key_status_states() {
        assert_eq!(
            parse_key_status(br#"{"configured":true,"status":"configured"}"#).unwrap(),
            KeyState::Configured
        );
        assert_eq!(
            parse_key_status(br#"{"configured":false,"status":"absent"}"#).unwrap(),
            KeyState::Absent
        );
        assert_eq!(
            parse_key_status(br#"{"configured":false,"status":"unavailable"}"#).unwrap(),
            KeyState::Unavailable
        );
        assert_eq!(
            parse_key_status(br#"{"configured":false,"status":"timeout"}"#).unwrap(),
            KeyState::Timeout
        );
        assert_eq!(
            parse_key_status(br#"{"configured":true}"#).unwrap(),
            KeyState::Configured
        );
        assert_eq!(
            parse_key_status(br#"{"configured":false}"#).unwrap(),
            KeyState::Absent
        );
        assert!(parse_key_status(b"invalid").is_err());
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
