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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Start sessions with --dangerously-skip-permissions enabled.
    pub auto_approve_default: bool,
    /// Default screen-capture behavior on open.
    pub screen_capture: ScreenMode,
    /// Downscale captured screenshots wider than this pixel width (640..=3840).
    pub max_image_width: u32,
    /// Case-insensitive substrings matched against active window class/title to skip auto-capture.
    pub ignore_windows: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            auto_approve_default: false,
            screen_capture: ScreenMode::Manual,
            max_image_width: DEFAULT_IMAGE_WIDTH,
            ignore_windows: vec![
                "keepassxc".into(),
                "1password".into(),
                "bitwarden".into(),
                "seahorse".into(),
                "private browsing".into(),
                "incognito".into(),
            ],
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
        let file = match fs::File::options()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (Some(Self::default()), None);
            }
            Err(_) => return (None, Some("Config unreadable; safe mode enabled")),
        };
        let Ok(meta) = file.metadata() else {
            return (None, Some("Config unreadable; safe mode enabled"));
        };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            crate::log::line("config: skipped non-regular or oversized config.toml");
            return (None, Some("Config rejected; safe mode enabled"));
        }
        let mut text = String::new();
        if file
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > MAX_CONFIG_BYTES
        {
            crate::log::line("config: failed reading config.toml");
            return (None, Some("Config unreadable; safe mode enabled"));
        }
        let Ok(mut cfg) = toml::from_str::<Config>(&text) else {
            return (None, Some("Invalid config.toml; safe mode enabled"));
        };
        cfg.max_image_width = cfg.max_image_width.clamp(MIN_IMAGE_WIDTH, MAX_IMAGE_WIDTH);
        cfg.ignore_windows.retain(|s| !s.trim().is_empty());
        if cfg.ignore_windows.len() > 64 || cfg.ignore_windows.iter().any(|s| s.len() > 128) {
            crate::log::line(
                "config: ignore_windows permits 64 nonempty entries of at most 128 bytes each",
            );
            return (None, Some("ignore_windows limit exceeded; safe mode"));
        }
        for pattern in Self::default().ignore_windows {
            if !cfg
                .ignore_windows
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&pattern))
            {
                cfg.ignore_windows.push(pattern);
            }
        }
        (Some(cfg), None)
    }

    pub fn is_ignored_window(&self, class: &str, title: &str) -> bool {
        let class_l = class.to_lowercase();
        let title_l = title.to_lowercase();
        self.ignore_windows.iter().any(|pat| {
            let p = pat.trim().to_lowercase();
            !p.is_empty() && (class_l.contains(&p) || title_l.contains(&p))
        })
    }
}

pub fn state_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_STATE_HOME").filter(|v| Path::new(v).is_absolute()) {
        return Some(PathBuf::from(xdg).join("dropy"));
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state/dropy"))
}

pub fn config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| Path::new(v).is_absolute()) {
        return Some(PathBuf::from(xdg).join("dropy/config.toml"));
    }
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".config/dropy/config.toml"))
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
