use super::Config;
use serde::Deserialize;
use std::{process::Command, time::Duration};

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
    focused: bool,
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

pub(super) fn checked_desktop(config: &Config) -> Option<DesktopSnapshot> {
    let win = active_window()?;
    let monitor = focused_monitor()?;
    let mut cmd = Command::new("hyprctl");
    cmd.args(["clients", "-j"]);
    let bytes =
        crate::agy::run_stdout_bounded(cmd, 4 * 1024 * 1024, Duration::from_millis(300)).ok()?;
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

pub(super) fn window_label(win: &ActiveWindow) -> Option<String> {
    let class = win.class.trim();
    // Strip reverse-DNS prefixes (e.g., com.t3tools.T3Code -> T3Code) for compact chips.
    let short_class = class.rsplit('.').next().unwrap_or(class);
    let title = win.title.trim();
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
}
