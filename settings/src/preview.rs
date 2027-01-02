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
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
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

pub(crate) fn resolve_overlay_path(current_exe: &Path) -> PathBuf {
    let installed = current_exe.with_file_name("toggle");
    if installed.exists() {
        return installed;
    }
    let dev = current_exe.with_file_name("droppy");
    if dev.exists() {
        return dev;
    }
    installed
}

pub fn overlay() -> Result<Command> {
    let path = resolve_overlay_path(&std::env::current_exe()?);
    Ok(Command::new(path))
}

pub(crate) fn run_overlay_raw(
    args: &[&str],
    stdin_data: Option<&[u8]>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    let mut cmd = overlay()?;
    cmd.args(args);
    let (status, bytes) = crate::subproc::run_bounded(
        cmd,
        stdin_data,
        Some(max_bytes),
        timeout,
        "Overlay command timed out",
        false,
        None,
    )
    .context("Install toggle beside droppy-settings")?;
    let status = status.context("Overlay command did not exit")?;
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
    pub sandbox: Option<bool>,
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
        sandbox: v.get("sandbox").and_then(serde_json::Value::as_bool),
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
        bail!("Empty IPC response from toggle");
    }
    let v = serde_json::from_slice::<serde_json::Value>(bytes)
        .context("Invalid response from toggle")?;
    match v.get("status").and_then(serde_json::Value::as_str) {
        Some("ok") => Ok(IpcOutcome::Applied),
        Some("not_running") => Ok(IpcOutcome::NotRunning),
        Some("busy") => bail!("droppy is busy"),
        Some("error") => {
            let reason = v
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Invalid configuration");
            bail!("{reason}");
        }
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
    ok: Option<bool>,
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<String>,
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
    let mut seen = std::collections::HashSet::new();
    Ok(res
        .models
        .into_iter()
        .filter(|m| seen.insert(m.clone()))
        .collect())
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
    if res.ok == Some(false) {
        bail!(
            "{}",
            res.message
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| "Key status unavailable".into())
        );
    }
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
    let cap = key_name
        .len()
        .saturating_add(secret.len().saturating_mul(2))
        .saturating_add(128);
    let mut input = zeroize::Zeroizing::new(Vec::with_capacity(cap));
    serde_json::to_writer(&mut *input, &KeyStoreReq { key_name, secret })?;
    let bytes = run_overlay(
        &["--key-store"],
        Some(&input),
        MAX_STATUS_BYTES,
        KEYRING_TIMEOUT,
    )?;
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

fn decode_preview(bytes: &[u8]) -> Result<RgbaImage> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.into_rgba8())
}

impl Request {
    pub fn render(&self, owner: std::sync::Weak<()>) -> Result<Arc<RenderImage>> {
        let input = serde_json::to_vec(&(&self.appearance, self.expanded))?;
        let mut cmd = overlay()?;
        cmd.arg("--settings-preview");
        let (status, bytes) = crate::subproc::run_bounded(
            cmd,
            Some(&input),
            Some(MAX_PREVIEW_BYTES),
            PREVIEW_TIMEOUT,
            "Preview timed out",
            false,
            Some(owner),
        )?;
        ensure!(
            status.is_some_and(|s| s.success()),
            "Preview command failed"
        );
        let layer = decode_preview(&bytes)?;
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
            // The shell shadow is pure black. Low-opacity glass (24% in
            // Optical Glass) still needs blur behind the entire surface.
            if (pixel[3] > 80 || (pixel[3] > 0 && pixel.0[..3] != [0; 3]))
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
    fn preview_dimensions_are_bounded() {
        for (w, h, valid) in [(608, 402, true), (2049, 1, false), (1, 2049, false)] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            RgbaImage::new(w, h)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            assert_eq!(decode_preview(bytes.get_ref()).is_ok(), valid);
        }
        assert!(decode_preview(b"invalid").is_err());
    }

    #[test]
    fn resolves_overlay_sibling_binary() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("droppy-settings");
        let toggle = dir.path().join("toggle");
        let droppy = dir.path().join("droppy");

        assert_eq!(resolve_overlay_path(&current), toggle);

        std::fs::write(&droppy, b"").unwrap();
        assert_eq!(resolve_overlay_path(&current), droppy);

        std::fs::write(&toggle, b"").unwrap();
        assert_eq!(resolve_overlay_path(&current), toggle);

        std::fs::remove_file(&droppy).unwrap();
        assert_eq!(resolve_overlay_path(&current), toggle);
    }

    #[test]
    fn parses_ollama_models_envelope() {
        let ok = parse_ollama_models(
            br#"{"ok":true,"models":["qwen3:4b-instruct","qwen3:4b-instruct"]}"#,
        )
        .unwrap();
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
        assert_eq!(legacy.sandbox, None);
        for enabled in [true, false] {
            let json = serde_json::json!({"status":"running","provider":"agy","sandbox":enabled});
            assert_eq!(
                parse_overlay_status(json.to_string().as_bytes()).sandbox,
                Some(enabled)
            );
        }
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
        assert!(parse_ipc_outcome(b"").is_err());
        assert!(parse_ipc_outcome(b"  \n").is_err());
        assert!(
            parse_ipc_outcome(br#"{"status":"error","reason":"Invalid config"}"#)
                .unwrap_err()
                .to_string()
                .contains("Invalid config")
        );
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
        let err = parse_key_status(
            br#"{"ok":false,"configured":false,"status":"unavailable","message":"Invalid key name"}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Invalid key name"));
    }

    #[test]
    fn blur_stays_inside_overlay() {
        let bg = wallpaper(2, 120, 80);
        let layer = RgbaImage::from_pixel(48, 36, image::Rgba([0, 0, 0, 128]));
        let mut low = RgbaImage::from_pixel(48, 36, image::Rgba([16, 18, 22, 61]));
        low.put_pixel(0, 0, image::Rgba([0, 0, 0, 42]));
        let clear = composite(&bg, &low, 0);
        let blurred = composite(&bg, &low, 10);
        assert_ne!(clear, blurred);
        assert_eq!(clear[(36, 22)], blurred[(36, 22)]);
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
