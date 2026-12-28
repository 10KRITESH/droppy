// User preferences live in ~/.config/dropy/config.toml.
// Runtime state (last model, rotating log) lives separately in ~/.local/state/dropy/.
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MIN_IMAGE_WIDTH: u32 = 640;
const MAX_IMAGE_WIDTH: u32 = 3840;
const DEFAULT_IMAGE_WIDTH: u32 = 1280;

const PROTECTED: [&str; 6] = [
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
    /// Capture the active monitor when opening Dropy via the keybind.
    Auto,
    /// Capture only the focused window rectangle when opening Dropy.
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Material {
    Frost,
    #[default]
    Clear,
    Smoke,
    Opal,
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
    pub top_margin: u8,
    /// Percentage of the base animation speed (0..=200). `reduce_motion` always forces 0.
    pub animation_speed: u8,
    pub accent: Option<String>,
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
            top_margin: 16,
            animation_speed: 100,
            accent: None,
            reduce_motion: false,
            high_contrast: false,
        }
    }
}

impl Appearance {
    pub fn valid(&self) -> bool {
        self.opacity <= 100
            && self.blur <= 64
            && (16..=32).contains(&self.corner_radius)
            && self.shadow <= 100
            && self.top_margin <= 80
            && self.animation_speed <= 200
            && self.accent.as_deref().is_none_or(|s| {
                s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|c| c.is_ascii_hexdigit())
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub appearance: Option<Appearance>,
    pub start_expanded: bool,
    pub notify_on_finish: bool,
    pub notify_on_permission: bool,
    /// Start sessions with --dangerously-skip-permissions enabled.
    pub auto_approve_default: bool,
    /// Default screen-capture behavior on open.
    pub screen_capture: ScreenMode,
    /// Capture mode triggered by clicking the composer camera button.
    pub camera_mode: CameraMode,
    /// JPEG encoding quality for captured screenshots (60..=95).
    pub jpeg_quality: u8,
    /// Behavior when pressing Escape during an active task.
    pub escape_mode: EscapeMode,
    /// Minutes before an unanswered approval prompt auto-cancels (2..=30).
    pub permission_timeout_mins: u8,
    /// Downscale captured screenshots wider than this pixel width (640..=3840).
    pub max_image_width: u32,
    /// Case-insensitive substrings matched against active window class/title to skip auto-capture.
    pub ignore_windows: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            appearance: None,
            start_expanded: false,
            notify_on_finish: false,
            notify_on_permission: false,
            auto_approve_default: false,
            screen_capture: ScreenMode::Manual,
            camera_mode: CameraMode::Full,
            jpeg_quality: 80,
            escape_mode: EscapeMode::Cancel,
            permission_timeout_mins: 10,
            max_image_width: DEFAULT_IMAGE_WIDTH,
            ignore_windows: PROTECTED.map(str::to_owned).into(),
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
        if cfg.appearance.as_ref().is_some_and(|a| !a.valid()) {
            return Err("Invalid appearance; safe mode enabled");
        }
        if !(60..=95).contains(&cfg.jpeg_quality) {
            return Err("jpeg_quality must be 60..=95; safe mode enabled");
        }
        if !(2..=30).contains(&cfg.permission_timeout_mins) {
            return Err("permission_timeout_mins must be 2..=30; safe mode enabled");
        }
        cfg.max_image_width = cfg.max_image_width.clamp(MIN_IMAGE_WIDTH, MAX_IMAGE_WIDTH);
        cfg.ignore_windows.retain(|s| !s.trim().is_empty());
        if cfg.ignore_windows.len() > 64 || cfg.ignore_windows.iter().any(|s| s.len() > 128) {
            return Err("ignore_windows limit exceeded; safe mode");
        }
        // Protected defaults are policy, independent of the editable list.
        cfg.ignore_windows.retain(|s| !is_protected(s));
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

fn xdg_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os(var).filter(|v| Path::new(v).is_absolute()) {
        return Some(PathBuf::from(xdg).join("dropy"));
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join(fallback))
}

pub fn state_dir() -> Option<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state/dropy")
}

pub fn config_path() -> Option<PathBuf> {
    Some(xdg_dir("XDG_CONFIG_HOME", ".config/dropy")?.join("config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "blur=65",
            "accent='1234567'",
            "accent='#ffffffa'",
            "accent='#fgff00'",
            "material='glass'",
            "opactiy=1",
        ] {
            let text = format!("auto_approve_default=true\n[appearance]\n{appearance}");
            assert!(Config::parse(&text).is_err());
        }
        let appearance = Config::parse("[appearance]\naccent='#01fFaD'")
            .unwrap()
            .appearance
            .unwrap();
        assert_eq!(appearance.material, Material::Clear);
        assert_eq!(appearance.opacity, 65);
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
                ignore_windows: vec!["é".repeat(size); count],
                ..Default::default()
            };
            fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
            assert_eq!(Config::load_from(&path).is_some(), valid);
        }
    }
}
