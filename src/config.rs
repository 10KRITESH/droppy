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
    #[default]
    Auto,
    /// Capture only the focused window rectangle when opening Dropy.
    Window,
    /// Never auto-capture; capture only on explicit request/shortcut.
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
            screen_capture: ScreenMode::Auto,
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
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let safe = Self {
            screen_capture: ScreenMode::Manual,
            ..Self::default()
        };
        let file = match fs::File::options()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(_) => return safe,
        };
        let Ok(meta) = file.metadata() else {
            return safe;
        };
        if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
            crate::log::line("config: skipped non-regular or oversized config.toml");
            return safe;
        }
        let mut text = String::new();
        if file
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > MAX_CONFIG_BYTES
        {
            crate::log::line("config: failed reading config.toml");
            return safe;
        }
        match toml::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.sanitize();
                cfg
            }
            Err(_) => {
                crate::log::line("config: invalid config.toml, automatic capture disabled");
                safe
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.max_image_width = self.max_image_width.clamp(MIN_IMAGE_WIDTH, MAX_IMAGE_WIDTH);
        self.ignore_windows
            .retain(|s| !s.trim().is_empty() && s.len() <= 128);
        self.ignore_windows.truncate(64);
        for pattern in Self::default().ignore_windows {
            if !self
                .ignore_windows
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&pattern))
            {
                self.ignore_windows.push(pattern);
            }
        }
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
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.screen_capture, ScreenMode::Window);
        assert_eq!(cfg.max_image_width, MAX_IMAGE_WIDTH);
        assert!(!cfg.auto_approve_default);
        assert!(cfg.is_ignored_window("KeePassXC", ""));
        assert!(cfg.is_ignored_window("MyVault", "Home"));
        assert!(!cfg.is_ignored_window("kitty", "bash"));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn defaults_on_invalid_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("config.toml");
        fs::write(&path, "screen_capture = invalid").unwrap();
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.screen_capture, ScreenMode::Manual);
        fs::write(&path, "screen_captur = 'manual'").unwrap();
        assert_eq!(Config::load_from(&path).screen_capture, ScreenMode::Manual);
        fs::remove_file(&path).unwrap();
    }
}
