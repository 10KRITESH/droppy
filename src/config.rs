// User preferences live in ~/.config/droppy/config.toml.
// Runtime state (last model, rotating log) lives separately in ~/.local/state/droppy/.
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
pub const MIN_IMAGE_WIDTH: u32 = 640;
pub const MAX_IMAGE_WIDTH: u32 = 3840;
const DEFAULT_IMAGE_WIDTH: u32 = 1280;

pub(crate) const PROTECTED: [&str; 6] = [
    "keepassxc",
    "1password",
    "bitwarden",
    "seahorse",
    "private browsing",
    "incognito",
];

pub fn is_protected(pattern: &str) -> bool {
    PROTECTED
        .iter()
        .any(|s| s.eq_ignore_ascii_case(pattern.trim()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenMode {
    /// Capture the active monitor when opening droppy via the keybind.
    Auto,
    /// Capture only the focused window rectangle when opening droppy.
    Window,
    /// Never auto-capture; capture only on explicit request/shortcut.
    #[default]
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraMode {
    #[default]
    Full,
    Window,
    Region,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EscapeMode {
    #[default]
    Cancel,
    Hide,
}

pub const MAX_PRESETS: usize = 12;
pub const MAX_QUICK_PROMPTS: usize = 12;
const MAX_PROMPT_NAME_CHARS: usize = 40;
const MAX_PROMPT_BODY_CHARS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HorizontalAnchor {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconStyle {
    #[default]
    Classic,
    Glass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlassTone {
    #[default]
    Neutral,
    Cool,
    Warm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Balanced,
    Airy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptAttach {
    #[default]
    None,
    Full,
    Region,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePreset {
    pub name: String,
    pub appearance: Appearance,
}

pub const MAX_TOP_MARGIN: u8 = 80;
pub const MIN_CORNER_RADIUS: u8 = 16;
pub const MAX_CORNER_RADIUS: u8 = 32;
pub const MIN_PANEL_WIDTH: u16 = 420;
pub const MAX_PANEL_WIDTH: u16 = 580;
pub const MIN_MAX_HEIGHT: u16 = 160;
pub const MAX_MAX_HEIGHT: u16 = 256;
pub const MIN_BORDER_WIDTH: u8 = 5;
pub const MAX_BORDER_WIDTH: u8 = 20;
pub const MIN_FONT_SCALE: u8 = 90;
pub const MAX_FONT_SCALE: u8 = 125;
pub const MAX_IGNORE_RULES: usize = 64;
pub const MAX_IGNORE_RULE_BYTES: usize = 128;

impl AppearancePreset {
    pub fn valid(&self) -> bool {
        let name = self.name.trim();
        !name.is_empty()
            && name.chars().count() <= MAX_PROMPT_NAME_CHARS
            && !name.chars().any(|c| c.is_control() || has_bidi_control(c))
            && self.appearance.valid()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickPrompt {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub attach: PromptAttach,
}

pub fn has_bidi_override(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub fn has_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}') || has_bidi_override(c)
}

pub fn is_valid_ignore_rule(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= MAX_IGNORE_RULE_BYTES
        && !trimmed
            .chars()
            .any(|c| c.is_control() || has_bidi_control(c))
}

#[allow(dead_code)]
pub fn is_unsafe_prose_char(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t')) || has_bidi_override(c)
}

#[allow(dead_code)]
pub fn sanitize_label(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !has_bidi_control(*c))
        .collect()
}

#[allow(dead_code)]
pub fn sanitize_prose(s: &str) -> String {
    s.chars().filter(|c| !is_unsafe_prose_char(*c)).collect()
}

impl QuickPrompt {
    pub fn valid(&self) -> bool {
        let name = self.name.trim();
        let body = self.prompt.trim();
        !name.is_empty()
            && name.chars().count() <= MAX_PROMPT_NAME_CHARS
            && !name.chars().any(char::is_control)
            && !name.chars().any(has_bidi_control)
            && !body.is_empty()
            && body.chars().count() <= MAX_PROMPT_BODY_CHARS
            && !body
                .chars()
                .any(|c| (c.is_control() && !matches!(c, '\n' | '\t')) || has_bidi_control(c))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Material {
    Frost,
    #[default]
    Clear,
    Smoke,
    Opal,
    Liquid,
    Solid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub material: Material,
    pub opacity: u8,
    /// Blur radius for the sample wallpaper in the settings preview.
    pub blur: u8,
    pub corner_radius: u8,
    pub shadow: u8,
    pub border_opacity: u8,
    /// Outline strength for inner controls (composer, bubble, capsule, chips).
    pub inner_border_opacity: u8,
    /// Border stroke width in tenths of a logical pixel (5..=20 -> 0.5..=2.0 px).
    pub border_width: u8,
    /// Darkness tint for Liquid Glass (0 = clear light glass, 100 = dark smoked glass).
    pub tint: u8,
    pub glass_tone: GlassTone,
    /// Optional hex color tint applied across all materials and states (`#RRGGBB`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_tint: Option<String>,
    /// Blend strength of `color_tint` (0..=100).
    pub color_tint_strength: u8,
    /// Top-left diagonal glass sheen strength (0..=100).
    pub sheen: u8,
    /// Static Liquid Glass edge lighting and depth (0..=100).
    pub optical_intensity: u8,
    /// Composer well fill strength (0..=100).
    pub composer_fill: u8,
    pub top_margin: u8,
    pub anchor: Anchor,
    pub horizontal_anchor: HorizontalAnchor,
    pub panel_width: u16,
    /// Maximum extra expanded transcript height in logical pixels (160..=256).
    pub max_height: u16,
    pub density: Density,
    /// Text scale percentage (90..=125).
    pub font_scale: u8,
    pub show_header_divider: bool,
    pub show_mascot_glow: bool,
    pub icon_style: IconStyle,
    pub compact_safety_pill: bool,
    /// Percentage of the base animation speed (0..=200). `reduce_motion` always forces 0.
    pub animation_speed: u8,
    pub follow_ryoku_colors: bool,
    pub reduce_motion: bool,
    pub high_contrast: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            material: Material::Clear,
            opacity: 65,
            blur: 16,
            corner_radius: 26,
            shadow: 100,
            border_opacity: 100,
            inner_border_opacity: 100,
            border_width: 10,
            tint: 100,
            glass_tone: GlassTone::Neutral,
            color_tint: None,
            color_tint_strength: 0,
            sheen: 35,
            optical_intensity: 0,
            composer_fill: 50,
            top_margin: 16,
            anchor: Anchor::Top,
            horizontal_anchor: HorizontalAnchor::Center,
            panel_width: 520,
            max_height: 232,
            density: Density::Balanced,
            font_scale: 100,
            show_header_divider: true,
            show_mascot_glow: true,
            icon_style: IconStyle::Classic,
            compact_safety_pill: false,
            animation_speed: 100,
            follow_ryoku_colors: true,
            reduce_motion: false,
            high_contrast: false,
        }
    }
}

pub fn parse_hex_rgb(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

impl Appearance {
    pub fn effective_opacity(&self) -> u8 {
        if self.high_contrast || self.material == Material::Solid {
            100
        } else {
            self.opacity.min(100)
        }
    }

    pub fn valid(&self) -> bool {
        self.opacity <= 100
            && self.blur <= 64
            && (MIN_CORNER_RADIUS..=MAX_CORNER_RADIUS).contains(&self.corner_radius)
            && self.shadow <= 100
            && self.border_opacity <= 100
            && self.inner_border_opacity <= 100
            && (MIN_BORDER_WIDTH..=MAX_BORDER_WIDTH).contains(&self.border_width)
            && self.tint <= 100
            && self.color_tint_strength <= 100
            && self
                .color_tint
                .as_deref()
                .is_none_or(|c| parse_hex_rgb(c).is_some())
            && self.sheen <= 100
            && self.optical_intensity <= 100
            && self.composer_fill <= 100
            && self.top_margin <= MAX_TOP_MARGIN
            && (MIN_PANEL_WIDTH..=MAX_PANEL_WIDTH).contains(&self.panel_width)
            && (MIN_MAX_HEIGHT..=MAX_MAX_HEIGHT).contains(&self.max_height)
            && (MIN_FONT_SCALE..=MAX_FONT_SCALE).contains(&self.font_scale)
            && self.animation_speed <= 200
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    #[default]
    Agy,
    OpenCode,
    Codex,
    Claude,
    Pi,
    Ollama,
    #[serde(rename = "openai-compat")]
    OpenAiCompat,
    Anthropic,
}

impl ProviderKind {
    // Consumed by the standalone droppy-settings crate via #[path].
    #[allow(dead_code)]
    pub const ALL: [Self; 8] = [
        Self::Agy,
        Self::OpenCode,
        Self::Codex,
        Self::Claude,
        Self::Pi,
        Self::Ollama,
        Self::OpenAiCompat,
        Self::Anthropic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Agy => "AGY",
            Self::OpenCode => "OpenCode",
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Pi => "Pi",
            Self::Ollama => "Ollama",
            Self::OpenAiCompat => "OpenAI-compat",
            Self::Anthropic => "Anthropic",
        }
    }

    pub fn default_endpoint(self) -> Option<&'static str> {
        match self {
            Self::Ollama => Some("http://127.0.0.1:11434"),
            Self::OpenAiCompat => Some("https://api.openai.com"),
            Self::Anthropic => Some("https://api.anthropic.com"),
            _ => None,
        }
    }

    pub fn default_key_name(self) -> Option<&'static str> {
        match self {
            Self::OpenAiCompat => Some("openai"),
            Self::Anthropic => Some("anthropic"),
            Self::Ollama => Some("ollama"),
            _ => None,
        }
    }

    pub fn env_var_name(self) -> Option<&'static str> {
        match self {
            Self::Codex | Self::OpenAiCompat => Some("OPENAI_API_KEY"),
            Self::Claude | Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            _ => None,
        }
    }

    pub fn binary_name(self) -> Option<&'static str> {
        match self {
            Self::Agy => Some("agy"),
            Self::OpenCode => Some("opencode"),
            Self::Codex => Some("codex"),
            Self::Claude => Some("claude"),
            Self::Pi => Some("pi"),
            _ => None,
        }
    }

    // Consumed by the standalone droppy-settings crate via #[path].
    #[allow(dead_code)]
    pub fn needs_endpoint(self) -> bool {
        matches!(self, Self::Ollama | Self::OpenAiCompat | Self::Anthropic)
    }

    // Consumed by the standalone droppy-settings crate via #[path].
    #[allow(dead_code)]
    pub fn supports_key(self) -> bool {
        matches!(self, Self::Ollama | Self::OpenAiCompat | Self::Anthropic)
    }

    // Consumed by the standalone droppy-settings crate via #[path] (and tests).
    #[allow(dead_code)]
    pub fn supports_tools(self) -> bool {
        matches!(
            self,
            Self::Agy | Self::OpenCode | Self::Codex | Self::Claude
        )
    }

    pub fn supports_approvals(self) -> bool {
        matches!(self, Self::Agy)
    }

    pub fn supports_images(self) -> bool {
        matches!(
            self,
            Self::Agy | Self::Pi | Self::Ollama | Self::OpenAiCompat | Self::Anthropic
        )
    }

    // Consumed by the standalone droppy-settings crate via #[path].
    #[allow(dead_code)]
    pub fn is_local_default(self) -> bool {
        matches!(self, Self::Ollama)
    }
}

fn split_host_port(authority: &str) -> Result<(&str, Option<u16>), &'static str> {
    if authority.is_empty() || authority.contains('@') {
        return Err("Invalid endpoint authority");
    }
    let (host, port_str) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((h, after)) = rest.split_once(']') else {
            return Err("Invalid IPv6 host");
        };
        let port = if after.is_empty() {
            None
        } else {
            Some(after.strip_prefix(':').ok_or("Invalid endpoint port")?)
        };
        (h, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return Err("Missing endpoint host");
    }
    let port = match port_str {
        Some(p) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Invalid endpoint port");
            }
            let n: u16 = p.parse().map_err(|_| "Invalid endpoint port")?;
            if n == 0 {
                return Err("Invalid endpoint port");
            }
            Some(n)
        }
        None => None,
    };
    Ok((host, port))
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| match ip {
            IpAddr::V4(v4) => v4 == Ipv4Addr::LOCALHOST,
            IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST,
        })
}

pub(crate) fn web_host(authority: &str) -> Result<&str, &'static str> {
    let (host, _) = split_host_port(authority)?;
    let is_ipv6 = authority.starts_with('[');
    if is_ipv6 {
        if host.parse::<Ipv6Addr>().is_err() {
            return Err("Invalid IPv6 host");
        }
    } else if !valid_dns_host(host) {
        return Err("Invalid endpoint host");
    }
    Ok(host)
}

fn valid_dns_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub fn is_loopback_endpoint(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    matches!(split_host_port(authority), Ok((host, _)) if is_loopback_host(host))
}

pub fn validate_endpoint_url(url: &str) -> Result<String, &'static str> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err("Endpoint must be 1..=256 characters");
    }
    if trimmed
        .bytes()
        .any(|b| b <= b' ' || b == 0x7f || b == b'\\' || b == b'?' || b == b'#')
    {
        return Err("Endpoint contains invalid characters");
    }
    let (is_http, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (false, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (true, r)
    } else {
        return Err("Endpoint must start with https:// or loopback http://");
    };
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (rest, None),
    };
    let host = web_host(authority)?;
    if is_http && !is_loopback_host(host) {
        return Err("HTTP endpoints must use localhost, 127.0.0.1, or [::1]; use HTTPS remotely");
    }
    if let Some(p) = path
        && (p
            .bytes()
            .any(|b| !b.is_ascii_alphanumeric() && !b"/-_.~".contains(&b))
            || p.split('/').any(|seg| seg == ".."))
    {
        return Err("Invalid endpoint path");
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

pub fn validate_provider_model(model: &str) -> Result<(), &'static str> {
    let trimmed = model.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err("Model ID must be 1..=128 characters");
    }
    if trimmed.starts_with('-') || trimmed.contains("..") {
        return Err("Invalid model ID");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-' | b'#'))
    {
        return Err("Model ID contains unsupported characters");
    }
    Ok(())
}

pub fn validate_key_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() || name.len() > 64 {
        return Err("Key name must be 1..=64 characters");
    }
    if name.starts_with('-') || name.starts_with('.') {
        return Err("Invalid key name");
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err("Key name contains unsupported characters");
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_project: Option<String>,
    pub pi_edit: bool,
    pub pi_files_only: bool,
    pub pi_web: bool,
    pub pi_desktop: bool,
    pub pi_auto_allow: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_local: Option<PiLocal>,
    pub active: ProviderKind,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    /// Keyring entry identifier only — never store raw API keys in config.toml.
    pub key_name: Option<String>,
    /// Opt-in fallback to the provider's single standard env var when keyring is unset.
    pub env_fallback: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PiLocal {
    pub model: String,
    pub context: u32,
    pub reply: u32,
    pub temperature: u8,
    pub top_p: u8,
    pub thinking: bool,
}

impl Default for PiLocal {
    fn default() -> Self {
        Self {
            model: String::new(),
            context: 4096,
            reply: 1024,
            temperature: 7,
            top_p: 95,
            thinking: false,
        }
    }
}

impl PiLocal {
    pub fn context_for(name: &str) -> u32 {
        match name.rsplit_once(':') {
            Some((base, tag)) if base.starts_with("droppy-") => match tag {
                "8k" => 8192,
                "16k" => 16384,
                "32k" => 32768,
                _ => 4096,
            },
            _ => 4096,
        }
    }

    fn valid(&self) -> Result<(), &'static str> {
        if self.model.is_empty() {
            return Err("Select an installed Ollama model for Pi.");
        }
        validate_provider_model(&self.model)?;
        if self.model.trim() != self.model
            || self.model.to_ascii_lowercase().contains("cloud")
            || self.model.contains('#')
        {
            return Err("Choose a local Ollama model.");
        }
        if !matches!(self.context, 4096 | 8192 | 16384 | 32768)
            || !matches!(self.reply, 512 | 1024 | 2048 | 4096)
            || self.reply > self.context / 2
            || self.temperature > 15
            || !(1..=100).contains(&self.top_p)
        {
            return Err("Invalid Pi context, reply length or sampling settings.");
        }
        Ok(())
    }
}

/// The effective Pi policy. No action approvals are stored here.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct PiAccess {
    pub folder: Option<String>,
    pub files_only: bool,
    pub edit: bool,
    pub web: bool,
    pub desktop: bool,
    pub auto_allow: bool,
}
impl PiAccess {
    pub fn terminal(&self) -> bool {
        self.folder.is_some() && !self.files_only
    }
    pub fn tools(&self) -> Vec<&'static str> {
        let mut tools = Vec::with_capacity(18);
        if self.folder.is_some() {
            tools.extend([
                "list",
                "read",
                "search",
                "find_files",
                "git_status",
                "git_diff",
            ]);
            if self.desktop {
                tools.push("open_file");
            }
            if self.terminal() {
                tools.push("run");
            }
            if self.edit {
                tools.extend(["write", "edit"]);
            }
        }
        if self.desktop {
            tools.extend([
                "system_info",
                "resource_usage",
                "list_windows",
                "open_application",
                "clipboard_read",
                "screenshot",
            ]);
        }
        if self.web {
            tools.extend(["search_web", "read_url_content"]);
        }
        tools
    }
}

impl ProviderConfig {
    pub fn effective_endpoint(&self) -> Option<String> {
        if let Some(ep) = non_empty(self.endpoint.as_deref()) {
            return Some(ep.trim_end_matches('/').to_owned());
        }
        self.active.default_endpoint().map(str::to_owned)
    }

    pub fn effective_key_name(&self) -> Option<&str> {
        non_empty(self.key_name.as_deref()).or_else(|| self.active.default_key_name())
    }

    pub fn is_local(&self) -> bool {
        match self.active {
            ProviderKind::Pi => self.pi_local.is_some(),
            ProviderKind::Ollama => self
                .effective_endpoint()
                .is_none_or(|ep| is_loopback_endpoint(&ep)),
            ProviderKind::OpenAiCompat | ProviderKind::Anthropic => self
                .effective_endpoint()
                .is_some_and(|ep| is_loopback_endpoint(&ep)),
            _ => false,
        }
    }

    pub fn pi_access(&self) -> PiAccess {
        if self.active != ProviderKind::Pi {
            return PiAccess::default();
        }
        PiAccess {
            folder: self.pi_project.clone(),
            files_only: self.pi_files_only,
            edit: self.pi_edit,
            web: self.pi_web,
            desktop: self.pi_desktop,
            auto_allow: self.pi_auto_allow,
        }
    }

    pub fn valid(&self) -> Result<(), &'static str> {
        if let Some(folder) = &self.pi_project {
            let path = Path::new(folder);
            if self.active != ProviderKind::Pi
                || !path.is_absolute()
                || path.parent().is_none()
                || folder.len() > 1024
                || folder
                    .chars()
                    .any(|c| c.is_control() || has_bidi_control(c))
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err("Choose an absolute Pi project folder, not the filesystem root.");
            }
        } else if self.pi_edit {
            return Err("Choose a project folder before enabling Pi edits.");
        }
        if self.pi_desktop && self.active != ProviderKind::Pi {
            return Err("Desktop access requires Pi.");
        }
        if self.pi_auto_allow && self.active != ProviderKind::Pi {
            return Err("Always allow requires Pi.");
        }
        if self.pi_web && self.active != ProviderKind::Pi {
            return Err("Web access requires the Pi provider.");
        }
        if let Some(local) = &self.pi_local {
            if self.active != ProviderKind::Pi {
                return Err("Pi settings require the Pi provider.");
            }
            local.valid()?;
        }
        if let Some(ep) = non_empty(self.endpoint.as_deref()) {
            validate_endpoint_url(ep)?;
        }
        if let Some(m) = non_empty(self.model.as_deref()) {
            validate_provider_model(m)?;
        }
        if let Some(k) = non_empty(self.key_name.as_deref()) {
            validate_key_name(k)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub appearance: Option<Appearance>,
    pub provider: ProviderConfig,
    pub start_expanded: bool,
    pub new_chat_on_open: bool,
    pub confirm_quit_active: bool,
    pub prewarm_session: bool,
    pub auto_scroll: bool,
    pub show_tool_activity: bool,
    pub notify_on_finish: bool,
    pub notify_on_permission: bool,
    /// Start sessions with --dangerously-skip-permissions enabled.
    pub auto_approve_default: bool,
    /// Request AGY isolation for new chats, independently of command approvals.
    pub sandbox_default: bool,
    /// Default screen-capture behavior on open.
    pub screen_capture: ScreenMode,
    /// Capture mode triggered by clicking the composer camera button.
    pub camera_mode: CameraMode,
    /// Delay before capturing screenshots (0..=5000 ms).
    pub capture_delay_ms: u16,
    /// Warn when attaching a region capture that bypasses ignore rules.
    pub warn_region_capture: bool,
    /// Show resolution and encoded size in the attachment chip.
    pub show_attachment_size: bool,
    /// JPEG encoding quality for captured screenshots (60..=95).
    pub jpeg_quality: u8,
    /// Behavior when pressing Escape during an active task.
    pub escape_mode: EscapeMode,
    /// Hide the overlay instead of quitting when clicking the × button.
    pub close_hides: bool,
    /// Dismiss the overlay when it loses keyboard/pointer focus (disable to allow screenshots).
    pub close_on_focus_loss: bool,
    /// Minutes before an unanswered approval prompt auto-cancels (2..=30).
    pub permission_timeout_mins: u8,
    /// Downscale captured screenshots wider than this pixel width (640..=3840).
    pub max_image_width: u32,
    /// Case-insensitive substrings matched against active window class/title to skip auto-capture.
    pub ignore_windows: Vec<String>,
    /// Saved named appearance looks (max 12).
    pub presets: Vec<AppearancePreset>,
    /// Saved reusable quick prompts (max 12).
    pub quick_prompts: Vec<QuickPrompt>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            appearance: None,
            provider: ProviderConfig::default(),
            start_expanded: false,
            new_chat_on_open: false,
            confirm_quit_active: false,
            prewarm_session: true,
            auto_scroll: false,
            show_tool_activity: true,
            notify_on_finish: false,
            notify_on_permission: false,
            auto_approve_default: false,
            sandbox_default: false,
            screen_capture: ScreenMode::Manual,
            camera_mode: CameraMode::Full,
            capture_delay_ms: 0,
            warn_region_capture: true,
            show_attachment_size: true,
            jpeg_quality: 80,
            escape_mode: EscapeMode::Cancel,
            close_hides: false,
            close_on_focus_loss: true,
            permission_timeout_mins: 10,
            max_image_width: DEFAULT_IMAGE_WIDTH,
            ignore_windows: PROTECTED.map(str::to_owned).into(),
            presets: Vec::new(),
            quick_prompts: Vec::new(),
        }
    }
}

impl Config {
    pub fn load_with_reason() -> (Option<Self>, Option<&'static str>) {
        let Some(path) = config_path() else {
            return (None, Some("Config path unavailable; safe mode enabled"));
        };
        let (cfg, reason) = Self::load_from_with_reason(&path);
        if cfg.is_none() {
            crate::log::line(
                "config: invalid or unreadable config.toml, automatic/--with-screen capture and approval disabled",
            );
        }
        (cfg, reason)
    }

    #[cfg(test)]
    pub fn load_from(path: &Path) -> Option<Self> {
        Self::load_from_with_reason(path).0
    }

    pub fn load_from_with_reason(path: &Path) -> (Option<Self>, Option<&'static str>) {
        match Self::read_text(path).and_then(|text| Self::parse(&text)) {
            Ok(cfg) => (Some(cfg), None),
            Err(reason) => (None, Some(reason)),
        }
    }

    pub(crate) fn read_text(path: &Path) -> Result<String, &'static str> {
        const UNREADABLE: &str = "Config unreadable; safe mode enabled";
        match parent_dir_is_private(path) {
            Some(true) => {}
            Some(false) => return Err("Config directory permissions unsafe; safe mode enabled"),
            None => return Ok(String::new()),
        }
        let file = match fs::File::options()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(_) => return Err(UNREADABLE),
        };
        let meta = file.metadata().map_err(|_| UNREADABLE)?;
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            return Err("Config rejected; safe mode enabled");
        }
        let mut text = String::new();
        file.take(MAX_CONFIG_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|_| UNREADABLE)?;
        Ok(text)
    }

    pub(crate) fn parse(text: &str) -> Result<Self, &'static str> {
        if text.len() as u64 > MAX_CONFIG_BYTES {
            return Err("Config too large; safe mode enabled");
        }
        let mut cfg: Config =
            toml::from_str(text).map_err(|_| "Invalid config.toml; safe mode enabled")?;
        // Clamp legacy max_height values (257..=340) to the overlay ceiling so existing configs load cleanly.
        const LEGACY_MAX_MAX_HEIGHT: u16 = 340;
        if let Some(a) = cfg.appearance.as_mut()
            && (MAX_MAX_HEIGHT + 1..=LEGACY_MAX_MAX_HEIGHT).contains(&a.max_height)
        {
            a.max_height = MAX_MAX_HEIGHT;
        }
        for preset in &mut cfg.presets {
            if (MAX_MAX_HEIGHT + 1..=LEGACY_MAX_MAX_HEIGHT).contains(&preset.appearance.max_height)
            {
                preset.appearance.max_height = MAX_MAX_HEIGHT;
            }
        }
        if cfg.appearance.as_ref().is_some_and(|a| !a.valid()) {
            return Err("Invalid appearance; safe mode enabled");
        }
        cfg.provider.valid()?;
        if !(60..=95).contains(&cfg.jpeg_quality) {
            return Err("jpeg_quality must be 60..=95; safe mode enabled");
        }
        if cfg.capture_delay_ms > 5000 {
            return Err("capture_delay_ms must be 0..=5000; safe mode enabled");
        }
        if !(2..=30).contains(&cfg.permission_timeout_mins) {
            return Err("permission_timeout_mins must be 2..=30; safe mode enabled");
        }
        if cfg.presets.len() > MAX_PRESETS
            || cfg.presets.iter().any(|p| !p.valid())
            || has_duplicate_names(cfg.presets.iter().map(|p| p.name.as_str()))
        {
            return Err("Invalid appearance presets; safe mode enabled");
        }
        if cfg.quick_prompts.len() > MAX_QUICK_PROMPTS
            || cfg.quick_prompts.iter().any(|p| !p.valid())
            || has_duplicate_names(cfg.quick_prompts.iter().map(|p| p.name.as_str()))
        {
            return Err("Invalid quick prompts; safe mode enabled");
        }
        cfg.max_image_width = cfg.max_image_width.clamp(MIN_IMAGE_WIDTH, MAX_IMAGE_WIDTH);
        cfg.ignore_windows
            .retain(|s| !s.trim().is_empty() && !is_protected(s));
        if cfg.ignore_windows.len() > MAX_IGNORE_RULES
            || cfg.ignore_windows.iter().any(|s| !is_valid_ignore_rule(s))
        {
            return Err("ignore_windows limit or rule invalid; safe mode");
        }
        // Protected defaults are policy, independent of the editable list.
        cfg.ignore_windows.extend(PROTECTED.map(str::to_owned));
        Ok(cfg)
    }

    pub fn matching_rule(&self, class: &str, title: &str) -> Option<&str> {
        let class_l = class.to_lowercase();
        let title_l = title.to_lowercase();
        self.ignore_windows.iter().find_map(|pat| {
            let p = pat.trim().to_lowercase();
            (!p.is_empty() && (class_l.contains(&p) || title_l.contains(&p)))
                .then_some(pat.as_str())
        })
    }

    pub fn is_ignored_window(&self, class: &str, title: &str) -> bool {
        self.matching_rule(class, title).is_some()
    }
}

fn has_duplicate_names<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let mut seen: Vec<String> = Vec::new();
    for raw in names {
        let lower = raw.trim().to_ascii_lowercase();
        if seen.iter().any(|s| s == &lower) {
            return true;
        }
        seen.push(lower);
    }
    false
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

// Missing parent directory reports None; insecure ownership/type/write bits report Some(false).
// Group/world-readable 0755 is accepted; group/world write bits are rejected.
pub fn parent_dir_is_private(path: &Path) -> Option<bool> {
    let parent = path.parent()?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    match fs::symlink_metadata(parent) {
        Ok(meta) => Some(
            meta.is_dir()
                && meta.uid() == rustix::process::getuid().as_raw()
                && meta.mode() & 0o022 == 0,
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(false),
    }
}

fn xdg_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os(var).filter(|v| Path::new(v).is_absolute()) {
        return Some(PathBuf::from(xdg).join("droppy"));
    }
    let home = std::env::var_os("HOME").filter(|v| Path::new(v).is_absolute())?;
    Some(PathBuf::from(home).join(fallback))
}

pub fn state_dir() -> Option<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state/droppy")
}

pub fn config_path() -> Option<PathBuf> {
    Some(xdg_dir("XDG_CONFIG_HOME", ".config/droppy")?.join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_overrides_preserve_the_translucent_setting() {
        let mut a = Appearance {
            material: Material::Solid,
            opacity: 24,
            ..Default::default()
        };
        assert_eq!(a.effective_opacity(), 100);
        a.material = Material::Liquid;
        a.high_contrast = true;
        assert_eq!(a.effective_opacity(), 100);
        a.high_contrast = false;
        assert_eq!(a.effective_opacity(), 24);
    }

    #[test]
    fn parses_partial_and_clamps() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "screen_capture = \"window\"\nmax_image_width = 99999\nignore_windows = [\"vault\", \"\"]\n",
        )
        .unwrap();
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.screen_capture, ScreenMode::Window);
        assert_eq!(cfg.max_image_width, MAX_IMAGE_WIDTH);
        assert!(!cfg.auto_approve_default);
        assert!(!cfg.sandbox_default);
        assert!(cfg.is_ignored_window("KeePassXC", ""));
        assert!(cfg.is_ignored_window("MyVault", "Home"));
        assert!(!cfg.is_ignored_window("kitty", "bash"));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn validates_appearance_and_keeps_legacy_style_opt_in() {
        assert!(Config::parse("").unwrap().appearance.is_none());
        for appearance in [
            "opacity=101",
            "optical_intensity=101",
            "blur=65",
            "material='glass'",
            "opactiy=1",
        ] {
            let text = format!("auto_approve_default=true\n[appearance]\n{appearance}");
            assert!(Config::parse(&text).is_err());
        }
        let appearance = Config::parse("[appearance]\nmaterial='clear'")
            .unwrap()
            .appearance
            .unwrap();
        assert_eq!(appearance.material, Material::Clear);
        assert_eq!(appearance.opacity, 65);
        assert_eq!(appearance.optical_intensity, 0);
        assert_eq!(appearance.corner_radius, 26);
        assert_eq!(appearance.shadow, 100);
        assert_eq!(appearance.top_margin, 16);
        assert_eq!(appearance.animation_speed, 100);
        for bad in [
            "[appearance]\ncorner_radius=15",
            "[appearance]\ncorner_radius=33",
            "[appearance]\nshadow=101",
            "[appearance]\ntop_margin=81",
            "[appearance]\nanimation_speed=201",
            "jpeg_quality=59",
            "jpeg_quality=96",
            "permission_timeout_mins=1",
            "permission_timeout_mins=31",
            "camera_mode='invalid'",
            "escape_mode='invalid'",
        ] {
            assert!(Config::parse(bad).is_err(), "expected error for: {bad}");
        }
        let cfg = Config::parse(
            "camera_mode='region'\njpeg_quality=90\nescape_mode='hide'\npermission_timeout_mins=15\n",
        )
        .unwrap();
        assert_eq!(cfg.camera_mode, CameraMode::Region);
        assert_eq!(cfg.jpeg_quality, 90);
        assert_eq!(cfg.escape_mode, EscapeMode::Hide);
        assert_eq!(cfg.permission_timeout_mins, 15);
        assert_eq!(cfg.matching_rule("KeePassXC", ""), Some("keepassxc"));
        assert_eq!(cfg.matching_rule("kitty", "bash"), None);
        for bad in [
            "[appearance]\nborder_opacity=101",
            "[appearance]\npanel_width=400",
            "[appearance]\npanel_width=600",
            "[appearance]\nmax_height=159",
            "[appearance]\nmax_height=341",
            "capture_delay_ms=5001",
            "[[presets]]\nname=''\n[presets.appearance]",
            "[[quick_prompts]]\nname=\"bad\\nname\"\nprompt='hi'",
            "[[quick_prompts]]\nname='ok'\nprompt='   '",
        ] {
            assert!(Config::parse(bad).is_err(), "expected error for: {bad}");
        }
        let legacy_height = Config::parse(
            "[appearance]\nmax_height=340\n[[presets]]\nname='Tall'\n[presets.appearance]\nmax_height=300\n",
        )
        .unwrap();
        assert_eq!(legacy_height.appearance.unwrap().max_height, MAX_MAX_HEIGHT);
        assert_eq!(
            legacy_height.presets[0].appearance.max_height,
            MAX_MAX_HEIGHT
        );
        let rich = Config::parse(
            "new_chat_on_open=true\nconfirm_quit_active=true\nprewarm_session=false\ncapture_delay_ms=750\n[appearance]\nmaterial='solid'\nborder_opacity=40\nanchor='center'\npanel_width=560\nfollow_ryoku_colors=false\n[[presets]]\nname='Focus'\n[presets.appearance]\nmaterial='smoke'\n[[quick_prompts]]\nname='Explain'\nprompt='Explain this clearly.'\nattach='full'\n",
        )
        .unwrap();
        assert!(rich.new_chat_on_open);
        assert!(rich.confirm_quit_active);
        assert!(!rich.prewarm_session);
        assert_eq!(rich.capture_delay_ms, 750);
        let a = rich.appearance.unwrap();
        assert_eq!(a.material, Material::Solid);
        assert_eq!(a.border_opacity, 40);
        assert_eq!(a.anchor, Anchor::Center);
        assert_eq!(a.panel_width, 560);
        assert!(!a.follow_ryoku_colors);
        assert_eq!(rich.presets.len(), 1);
        assert_eq!(rich.quick_prompts.len(), 1);
        assert_eq!(rich.quick_prompts[0].attach, PromptAttach::Full);
    }

    #[test]
    fn rejects_invalid_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("config.toml");
        fs::write(&path, "screen_capture = invalid").unwrap();
        assert!(Config::load_from(&path).is_none());
        fs::write(&path, "screen_captur = 'manual'").unwrap();
        assert!(Config::load_from(&path).is_none());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn privacy_policy_limits_are_atomic() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        assert_eq!(
            Config::load_from(&path).unwrap().screen_capture,
            ScreenMode::Manual
        );
        for (count, size, valid) in [(64, 64, true), (65, 1, false), (1, 65, false)] {
            let config = Config {
                auto_approve_default: true,
                screen_capture: ScreenMode::Auto,
                ignore_windows: vec!["é".repeat(size); count]
                    .into_iter()
                    .chain(PROTECTED.map(str::to_owned))
                    .collect(),
                ..Default::default()
            };
            fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(Config::load_from(&path).is_some(), valid);
        }
    }

    #[test]
    fn validates_provider_config() {
        let def = Config::parse("").unwrap();
        assert_eq!(def.provider.active, ProviderKind::Agy);
        assert!(!def.provider.env_fallback);
        assert!(def.provider.valid().is_ok());

        for good in [
            "[provider]\nactive='ollama'\nendpoint='http://127.0.0.1:11434'\nmodel='qwen3:4b-instruct'",
            "[provider]\nactive='ollama'\nendpoint='http://localhost:11434/'",
            "[provider]\nactive='ollama'\nendpoint='http://[::1]:11434'",
            "[provider]\nactive='openai-compat'\nendpoint='https://openrouter.ai/api'\nmodel='openai/gpt-4o-mini'\nkey_name='openrouter_main'\nenv_fallback=true",
            "[provider]\nactive='opencode'\nmodel='anthropic/claude-sonnet-4#high'",
            "[provider]\nactive='anthropic'\nendpoint='https://api.anthropic.com'\nmodel='claude-sonnet-4-20250514'",
        ] {
            assert!(Config::parse(good).is_ok(), "expected ok for: {good}");
        }

        for bad in [
            "[provider]\nendpoint='http://api.openai.com'",
            "[provider]\nendpoint='http://10.0.0.5:11434'",
            "[provider]\nendpoint='https://user:pass@api.openai.com'",
            "[provider]\nendpoint='https://api.openai.com?key=secret'",
            "[provider]\nendpoint='https://api.openai.com#frag'",
            "[provider]\nendpoint='file:///etc/passwd'",
            "[provider]\nendpoint='https://api.openai.com:0'",
            "[provider]\nendpoint='http://[:::]:11434'",
            "[provider]\nendpoint='http://[::1::1]:11434'",
            "[provider]\nendpoint='https://---'",
            "[provider]\nendpoint='https://-foo.com'",
            "[provider]\nendpoint='https://foo-.com'",
            "[provider]\nendpoint='https://foo..com'",
            "[provider]\nendpoint='https://.example.com'",
            "[provider]\nendpoint='https://api.openai.com/v1/../admin'",
            "[provider]\nmodel='--dangerously-skip-permissions'",
            "[provider]\nmodel='../secret'",
            "[provider]\nmodel='bad model'",
            "[provider]\nkey_name='../bad'",
            "[provider]\nkey_name='-flag'",
            "[provider]\nkey_name='sk-secret value'",
            "[provider]\nactive='unknown'",
            "[provider]\napi_key='sk-plain'",
        ] {
            assert!(Config::parse(bad).is_err(), "expected error for: {bad}");
        }

        for good in [
            "[provider]\nactive='ollama'\nendpoint='http://LOCALHOST:11434'",
            "[provider]\nactive='ollama'\nendpoint='  '",
            "[provider]\nendpoint=''\nmodel='  '\nkey_name='   '",
            "[provider]\nactive='openai-compat'\nendpoint='https://Example.COM/api'\nmodel='gpt-4o'",
        ] {
            assert!(Config::parse(good).is_ok(), "expected ok for: {good}");
        }
        let blank = Config::parse(
            "[provider]\nactive='openai-compat'\nendpoint=''\nmodel=''\nkey_name='  '",
        )
        .unwrap();
        assert_eq!(
            blank.provider.effective_endpoint().as_deref(),
            Some("https://api.openai.com")
        );
        assert_eq!(blank.provider.effective_key_name(), Some("openai"));
        let trimmed = Config::parse("[provider]\nkey_name='  custom  '").unwrap();
        assert_eq!(trimmed.provider.effective_key_name(), Some("custom"));

        let ollama = Config::parse("[provider]\nactive='ollama'").unwrap();
        assert!(ollama.provider.is_local());
        let remote =
            Config::parse("[provider]\nactive='openai-compat'\nendpoint='https://api.openai.com'")
                .unwrap();
        assert!(!remote.provider.is_local());
        assert!(is_loopback_endpoint("http://LOCALHOST:11434"));
        assert!(is_loopback_endpoint("http://[0:0:0:0:0:0:0:1]:11434"));
    }

    #[test]
    fn rejects_bidi_controls_in_quick_prompts() {
        for prompt in [
            "hello\u{202E}world",
            "hello\u{200F}world",
            "hello\u{2066}world",
        ] {
            let cfg = Config {
                quick_prompts: vec![QuickPrompt {
                    name: "Safe".into(),
                    prompt: prompt.into(),
                    attach: PromptAttach::None,
                }],
                ..Default::default()
            };
            let text = toml::to_string(&cfg).unwrap();
            assert!(Config::parse(&text).is_err());
        }
        let cfg = Config {
            quick_prompts: vec![QuickPrompt {
                name: "Family".into(),
                prompt: "👨‍👩‍👧‍👦 status".into(),
                attach: PromptAttach::None,
            }],
            ..Default::default()
        };
        assert!(Config::parse(&toml::to_string(&cfg).unwrap()).is_ok());
    }

    #[test]
    fn config_read_rejects_group_or_world_writable_parent() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        fs::write(&path, "screen_capture='window'\n").unwrap();
        let (cfg, reason) = Config::load_from_with_reason(&path);
        assert!(cfg.is_some() && reason.is_none());
        for mode in [0o775, 0o757, 0o777] {
            fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode)).unwrap();
            let (cfg, reason) = Config::load_from_with_reason(&path);
            assert!(cfg.is_none(), "mode {mode:o} should be rejected");
            assert!(reason.is_some_and(|r| r.contains("permissions")));
        }
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Config::load_from(&path).is_some());
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            parent_dir_is_private(&tmp.path().join("config.toml")),
            Some(true)
        );
        assert_eq!(
            parent_dir_is_private(&tmp.path().join("nope/config.toml")),
            None
        );
    }

    #[test]
    fn ignore_rule_validation_and_shared_sanitizers() {
        assert!(is_valid_ignore_rule("1password"));
        assert!(!is_valid_ignore_rule("   "));
        assert!(!is_valid_ignore_rule(
            &"a".repeat(MAX_IGNORE_RULE_BYTES + 1)
        ));
        assert!(!is_valid_ignore_rule("bad\nrule"));
        assert!(!is_valid_ignore_rule("bad\u{202E}rule"));
        assert!(!is_valid_ignore_rule("bad\u{200F}rule"));

        assert!(Config::parse("ignore_windows = [\"bad\\u202Erule\"]\n").is_err());
        assert!(Config::parse("ignore_windows = [\"bad\\nrule\"]\n").is_err());
        let preset_bidi = AppearancePreset {
            name: "Dark\u{202E}".into(),
            appearance: Appearance::default(),
        };
        assert!(!preset_bidi.valid());

        // sanitize_prose keeps legitimate Unicode, RTL marks, Markdown, newlines & tabs; strips overrides/controls.
        let prose = "Hello 世界 **bold**\n\tمرحبا\u{200F} \u{202E}spoof\u{0007}!";
        let cleaned = sanitize_prose(prose);
        assert_eq!(cleaned, "Hello 世界 **bold**\n\tمرحبا\u{200F} spoof!");

        // sanitize_label strips all bidi controls (including U+061C/U+200E/U+200F) and controls.
        let label = "win\u{061C}\u{200E}\u{200F}\u{202E}\u{2066}\n!";
        assert_eq!(sanitize_label(label), "win!");
    }

    #[test]
    fn rejects_duplicate_preset_and_quick_prompt_names() {
        let dup_presets = "[[presets]]\nname='Focus'\n[presets.appearance]\nmaterial='clear'\n[[presets]]\nname=' focus '\n[presets.appearance]\nmaterial='smoke'\n";
        assert!(Config::parse(dup_presets).is_err());
        let dup_prompts = "[[quick_prompts]]\nname='Review'\nprompt='hi'\n[[quick_prompts]]\nname='review'\nprompt='bye'\n";
        assert!(Config::parse(dup_prompts).is_err());
    }
}
