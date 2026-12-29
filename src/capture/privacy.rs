use super::Config;
use serde::Deserialize;
use std::{
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[derive(Default, Deserialize, PartialEq)]
pub(super) struct ActiveWindow {
    address: String,
    class: String,
    title: String,
    pub(super) at: Option<[i32; 2]>,
    pub(super) size: Option<[i32; 2]>,
}

#[derive(Default, Deserialize, PartialEq)]
pub(super) struct HyprMonitor {
    pub(super) name: String,
    pub(super) x: i32,
    pub(super) y: i32,
    #[serde(default)]
    pub(super) width: i32,
    #[serde(default)]
    pub(super) height: i32,
    #[serde(default)]
    pub(super) scale: Option<f64>,
    #[serde(default)]
    pub(super) transform: i32,
    focused: bool,
}

impl HyprMonitor {
    pub(super) fn logical_size(&self) -> Option<(i32, i32)> {
        if self.width <= 0 || self.height <= 0 {
            return None;
        }
        let scale = self
            .scale
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);
        let mut w = (f64::from(self.width) / scale).round();
        let mut h = (f64::from(self.height) / scale).round();
        if self.transform.rem_euclid(2) == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        if w >= 1.0 && h >= 1.0 && w <= f64::from(i32::MAX) && h <= f64::from(i32::MAX) {
            Some((w as i32, h as i32))
        } else {
            None
        }
    }
}

#[derive(Deserialize)]
struct Client {
    address: String,
    class: String,
    title: String,
    mapped: bool,
    hidden: bool,
    visible: Option<bool>,
}

fn allowed(config: &Config, win: &ActiveWindow, clients: &[Client]) -> bool {
    let mut found = false;
    for c in clients
        .iter()
        .filter(|c| c.mapped && !c.hidden && c.visible != Some(false))
    {
        if config.is_ignored_window(&c.class, &c.title) {
            return false;
        }
        found |= !win.address.is_empty() && c.address == win.address;
    }
    found && !config.is_ignored_window(&win.class, &win.title)
}

pub(super) struct DesktopSnapshot {
    pub(super) win: ActiveWindow,
    pub(super) monitor: HyprMonitor,
    visible_clients: Vec<(String, String, String)>,
}

impl PartialEq for DesktopSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.win == other.win
            && self.monitor == other.monitor
            && self.visible_clients == other.visible_clients
    }
}

fn run_hyprctl(args: &[&str], limit: usize, cancel: &AtomicBool) -> Option<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut cmd = Command::new("hyprctl");
    crate::desktop_filter_env(&mut cmd);
    cmd.args(args);
    let (bytes, status) =
        crate::agy::collect_stdout(cmd, limit, Duration::from_millis(300), Some(cancel)).ok()?;
    (status.success() && !cancel.load(Ordering::Relaxed)).then_some(bytes)
}

pub(super) fn checked_desktop(config: &Config, cancel: &AtomicBool) -> Option<DesktopSnapshot> {
    let win = active_window(cancel)?;
    let monitor = focused_monitor(cancel)?;
    let bytes = run_hyprctl(&["clients", "-j"], 4 * 1024 * 1024, cancel)?;
    let clients: Vec<Client> = serde_json::from_slice(&bytes).ok()?;
    if monitor.name.is_empty() || !allowed(config, &win, &clients) {
        return None;
    }
    let mut visible_clients: Vec<_> = clients
        .into_iter()
        .filter(|c| c.mapped && !c.hidden && c.visible != Some(false))
        .map(|c| (c.address, c.class, c.title))
        .collect();
    visible_clients.sort();
    Some(DesktopSnapshot {
        win,
        monitor,
        visible_clients,
    })
}

fn active_window(cancel: &AtomicBool) -> Option<ActiveWindow> {
    let bytes = run_hyprctl(&["activewindow", "-j"], 64 * 1024, cancel)?;
    serde_json::from_slice(&bytes).ok()
}

fn focused_monitor(cancel: &AtomicBool) -> Option<HyprMonitor> {
    let bytes = run_hyprctl(&["monitors", "-j"], 64 * 1024, cancel)?;
    let list: Vec<HyprMonitor> = serde_json::from_slice(&bytes).ok()?;
    list.into_iter().find(|m| m.focused)
}

fn strip_label_unsafe(s: &str) -> String {
    crate::config::sanitize_label(s)
}

pub(super) fn window_label(win: &ActiveWindow) -> Option<String> {
    let class = strip_label_unsafe(win.class.trim());
    // Strip reverse-DNS prefixes (e.g., com.t3tools.T3Code -> T3Code) for compact chips.
    let short_class = class.rsplit('.').next().unwrap_or(&class).trim();
    let title = strip_label_unsafe(win.title.trim());
    let title = title.trim();
    if short_class.is_empty() && title.is_empty() {
        return None;
    }
    let raw = if !short_class.is_empty() && !title.is_empty() {
        format!("{short_class} — {title}")
    } else if !short_class.is_empty() {
        short_class.to_owned()
    } else {
        title.to_owned()
    };
    let end = raw.floor_char_boundary(raw.len().min(160));
    Some(raw[..end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_unknown_or_private_desktop() {
        let cfg = Config::default();
        let win = ActiveWindow {
            address: "1".into(),
            class: "editor".into(),
            ..Default::default()
        };
        let mut clients = vec![];
        assert!(!allowed(&cfg, &win, &clients));
        let client = |address: &str, class: &str| Client {
            address: address.into(),
            class: class.into(),
            title: String::new(),
            mapped: true,
            hidden: false,
            visible: Some(true),
        };
        clients.push(client("1", "editor"));
        assert!(allowed(&cfg, &win, &clients));
        clients.push(client("2", "KeePassXC"));
        assert!(!allowed(&cfg, &win, &clients));
    }

    #[test]
    fn cancelled_hyprctl_skips_spawn() {
        let cancel = AtomicBool::new(true);
        assert!(run_hyprctl(&["activewindow", "-j"], 64 * 1024, &cancel).is_none());
        assert!(checked_desktop(&Config::default(), &cancel).is_none());
    }

    #[test]
    fn window_label_strips_control_and_bidi_chars() {
        let win = ActiveWindow {
            address: "1".into(),
            class: "com.example.App\x07\u{202E}".into(),
            title: "Doc\n\u{2066}secret\u{2069}\x1b[31m".into(),
            ..Default::default()
        };
        assert_eq!(window_label(&win).as_deref(), Some("App — Docsecret[31m"));
        let only_unsafe = ActiveWindow {
            class: "\x00\u{202D}".into(),
            title: "\n\u{202E}".into(),
            ..Default::default()
        };
        assert!(window_label(&only_unsafe).is_none());
    }

    #[test]
    fn allowed_skips_hidden_and_checks_unknown_visibility() {
        let cfg = Config::default();
        let win = ActiveWindow {
            address: "1".into(),
            class: "editor".into(),
            ..Default::default()
        };
        let clients = vec![
            Client {
                address: "1".into(),
                class: "editor".into(),
                title: String::new(),
                mapped: true,
                hidden: false,
                visible: None,
            },
            Client {
                address: "2".into(),
                class: "KeePassXC".into(),
                title: String::new(),
                mapped: true,
                hidden: true,
                visible: Some(true),
            },
        ];
        // Hidden private window is ignored; visible: None active window is treated as visible.
        assert!(allowed(&cfg, &win, &clients));
        let visible_none_private = vec![
            Client {
                address: "1".into(),
                class: "editor".into(),
                title: String::new(),
                mapped: true,
                hidden: false,
                visible: Some(true),
            },
            Client {
                address: "2".into(),
                class: "KeePassXC".into(),
                title: String::new(),
                mapped: true,
                hidden: false,
                visible: None,
            },
        ];
        assert!(!allowed(&cfg, &win, &visible_none_private));
    }
}
