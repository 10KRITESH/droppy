//! Pi access is a chat-local override. Menus never enqueue an approval or run a command.
use crate::{
    app::App,
    config::{PiAccess, ProviderConfig, ProviderKind, QuickPrompt},
    ui::{Hit, Ui},
    worker::Worker,
};
use std::{path::PathBuf, time::Instant};

impl PiAccess {
    pub fn apply(self, p: &mut ProviderConfig) {
        p.pi_project = self.folder;
        p.pi_web = self.web;
        p.pi_desktop = self.desktop;
        p.pi_auto_allow = self.auto_allow;
        p.pi_edit = self.edit;
        p.pi_files_only = self.files_only;
    }
}

#[derive(Clone)]
enum Action {
    Browse(PathBuf),
    Share(PathBuf, bool),
    Terminal,
    Web,
    Edit,
    Desktop,
    AutoAllow,
    Disconnect,
    Done,
    Back,
    Disabled,
}

pub struct Menu {
    pub title: String,
    pub rows: Vec<QuickPrompt>,
    actions: Vec<Action>,
    send: bool,
}
impl Menu {
    fn new(title: impl Into<String>, send: bool) -> Self {
        Self {
            title: title.into(),
            send,
            rows: vec![],
            actions: vec![],
        }
    }
    fn add(&mut self, name: &str, desc: &str, action: Action) {
        self.actions.push(action);
        self.rows.push(QuickPrompt {
            name: name.into(),
            prompt: desc.into(),
            attach: Default::default(),
        });
    }
    fn directory(path: PathBuf, send: bool) -> Self {
        let mut menu = Self::new(path.display().to_string(), send);
        if menu
            .title
            .chars()
            .any(|c| c.is_control() || crate::config::has_bidi_control(c))
        {
            menu.title = "Unsupported folder name".into();
            menu.add("Back", "Return to tools", Action::Back);
            return menu;
        }
        menu.add("Back", "Return to tools", Action::Back);
        if let Some(parent) = path.parent() {
            menu.add(
                "Up",
                &parent.display().to_string(),
                Action::Browse(parent.into()),
            );
        }
        let Ok(entries) = std::fs::read_dir(&path) else {
            menu.add("Unavailable", "Cannot read this folder", Action::Disabled);
            return menu;
        };
        if menu.title.len() <= 1024 && crate::backend::cli::check_pi_project(&menu.title).is_ok() {
            menu.add(
                "Use folder",
                "Read files · offline terminal",
                Action::Share(path.clone(), false),
            );
            menu.add(
                "Files only",
                "List, read and search · no shell",
                Action::Share(path.clone(), true),
            );
        }
        let mut entries = entries;
        let mut dirs = entries
            .by_ref()
            .take(4096)
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                !n.chars()
                    .any(|c| c.is_control() || crate::config::has_bidi_control(c))
            })
            .collect::<Vec<_>>();
        let more = entries.next().is_some();
        dirs.sort_by_key(|n| (n.starts_with('.'), n.to_lowercase()));
        for name in dirs {
            menu.add(&name, "Open ›", Action::Browse(path.join(&name)));
        }
        if more {
            menu.add(
                "More folders",
                "Enter the path in Settings",
                Action::Disabled,
            );
        }
        menu
    }
}
impl Ui {
    pub fn menu_rows(&self) -> &[QuickPrompt] {
        self.tools_menu
            .as_ref()
            .map_or(&self.quick_prompts, |m| &m.rows)
    }
}
impl App {
    pub fn close_tools(&mut self) {
        self.folders = None;
        if self.ui.tools_menu.take().is_some() {
            self.ui.quick_picker_open = false;
            self.ui.quick_picker_idx = 0;
            self.ui.pressed = Hit::None;
            self.dirty = true;
        }
    }
    fn display_tools(&mut self, menu: Menu, idx: usize) {
        self.ui.picker.open = false;
        self.ui.quick_picker_idx = idx.min(menu.rows.len() - 1);
        self.ui.quick_picker_open = true;
        self.ui.tools_menu = Some(menu);
        self.ui.pressed = Hit::None;
        self.ui.keyboard_focus = Hit::None;
        self.ui.clear_selection();
        self.dirty = true;
    }
    pub fn toggle_tools(&mut self, now: Instant) {
        if self.ui.quick_picker_open && self.ui.tools_menu.is_some() {
            self.close_tools();
            return;
        }
        self.open_tools(now, false, 0);
    }
    pub fn toggle_auto_allow(&mut self) {
        if self.config.provider.active != ProviderKind::Pi
            || self.ui.invalid_config
            || self.ui.closing()
        {
            return;
        }
        if self.ui.chat.waiting || self.ui.chat.approval.is_some() {
            self.ui.notify("Stop the reply to change Always allow");
            return;
        }
        let mut a = self.config.provider.pi_access();
        a.auto_allow = !a.auto_allow;
        let enabled = a.auto_allow;
        self.pi_saved
            .get_or_insert_with(|| self.config.provider.pi_access());
        self.reset_provider_session();
        a.apply(&mut self.config.provider);
        self.apply_ui_prefs();
        self.ui.notify(if enabled {
            "Always allow · On"
        } else {
            "Always allow · Off"
        });
        self.dirty = true;
    }
    pub(crate) fn suggest_tools(&mut self, now: Instant) -> bool {
        if self.config.provider.active != ProviderKind::Pi || self.ui.invalid_config {
            return false;
        }
        let text = self.ui.draft.text.trim().to_ascii_lowercase();
        let text = ["can you ", "could you ", "would you "]
            .iter()
            .find_map(|p| text.strip_prefix(p))
            .unwrap_or(&text);
        let text = text.strip_prefix("please ").unwrap_or(text);
        let access = self.config.provider.pi_access();
        let needs_shell = !access.terminal()
            && (["run ", "execute ", "in terminal ", "in the terminal "]
                .iter()
                .any(|p| text.starts_with(p))
                || matches!(
                    text.split_whitespace().next(),
                    Some("ls" | "pwd" | "grep" | "rg" | "git" | "cat" | "du" | "tree")
                ));
        let needs_folder = access.folder.is_none()
            && [
                "find my ",
                "search my ",
                "read my ",
                "list files",
                "list my ",
                "show files",
                "open my ",
            ]
            .iter()
            .any(|p| text.starts_with(p));
        let needs_web = !access.web
            && ["search the web ", "search online ", "look up online "]
                .iter()
                .any(|p| text.starts_with(p));
        let needs_desktop = !access.desktop
            && [
                "show system",
                "system info",
                "list windows",
                "show windows",
                "open the browser",
                "open browser",
                "open files",
                "read clipboard",
                "read my clipboard",
                "take a screenshot",
                "capture a region",
                "check ram",
                "check memory",
                "check gpu",
                "check cpu",
                "resource usage",
                "how much ram",
                "what apps are open",
            ]
            .iter()
            .any(|p| text.starts_with(p));
        if !(needs_shell || needs_folder || needs_web || needs_desktop) {
            return false;
        }
        self.open_tools(
            now,
            true,
            if needs_desktop {
                4
            } else if needs_web {
                3
            } else if access.folder.is_some() {
                1
            } else {
                0
            },
        );
        true
    }
    fn open_tools(&mut self, now: Instant, send: bool, idx: usize) {
        if self.config.provider.active != ProviderKind::Pi
            || self.ui.invalid_config
            || self.ui.closing()
        {
            return;
        }
        if self.ui.chat.waiting || self.ui.chat.approval.is_some() {
            self.ui.notify("Stop the reply to change tools");
            return;
        }
        self.folders = None;
        self.ui.set_expanded(now, true);
        let a = self.config.provider.pi_access();
        let mut m = Menu::new(
            if send {
                "Review tools before sending"
            } else if self.ui.provider_local {
                "Pi · Local · tools for this chat"
            } else {
                "Pi · tools for this chat"
            },
            send,
        );
        let on = |v| if v { "On" } else { "Off" };
        let folder = a.folder.as_deref();
        let start = folder
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"));
        m.add(
            "Folder",
            folder.unwrap_or("Choose a folder for this chat"),
            Action::Browse(start),
        );
        m.add(
            "Terminal",
            &format!("{} · read-only, offline", on(a.terminal())),
            Action::Terminal,
        );
        m.add(
            "File changes",
            &format!("{} · review each edit", on(a.edit && folder.is_some())),
            Action::Edit,
        );
        m.add(
            "Web",
            &format!("{} · search and read URLs", on(a.web)),
            Action::Web,
        );
        m.add(
            "Desktop",
            &format!("{} · apps, system, clipboard, region", on(a.desktop)),
            Action::Desktop,
        );
        if folder.is_some() {
            m.add("Disconnect", "Remove folder access", Action::Disconnect);
        }
        m.add(
            "Always allow",
            &format!("{} · auto-approve every tool call", on(a.auto_allow)),
            Action::AutoAllow,
        );
        m.add(
            if send { "Send draft" } else { "Done" },
            if a.auto_allow {
                "Auto-approving actions"
            } else {
                "Ask before each action"
            },
            Action::Done,
        );
        self.display_tools(m, idx);
    }
    pub fn finish_browse(&mut self) {
        if !self.ui.quick_picker_open || self.ui.tools_menu.is_none() {
            self.folders = None;
            return;
        }
        if self.folders.as_ref().is_some_and(|w| w.is_finished()) {
            match self.folders.take().unwrap().join() {
                Ok(menu) => self.display_tools(menu, 0),
                Err(_) => self.open_tools(Instant::now(), false, 0),
            }
        }
    }
    pub fn restore_tools(&mut self) {
        if let Some(saved) = self.pi_saved.take() {
            self.reset_provider_session();
            saved.apply(&mut self.config.provider);
            self.apply_ui_prefs();
        }
    }
    pub fn tool_action(&mut self, index: usize, now: Instant) {
        let Some(menu) = self.ui.tools_menu.as_ref() else {
            return;
        };
        if !self.ui.quick_picker_open
            || self.ui.chat.waiting
            || self.ui.chat.approval.is_some()
            || self.ui.closing()
            || self.ui.invalid_config
            || self.config.provider.active != ProviderKind::Pi
        {
            return;
        }
        let send = menu.send;
        let Some(action) = menu.actions.get(index).cloned() else {
            return;
        };
        let mut a = self.config.provider.pi_access();
        match action {
            Action::Disabled => return,
            Action::Back => return self.open_tools(now, send, 0),
            Action::Browse(path) => {
                self.folders =
                    Worker::spawn("pi-folders", move || Menu::directory(path, send)).ok();
                let mut m = Menu::new(
                    if self.folders.is_some() {
                        "Loading folders…"
                    } else {
                        "Folder browser unavailable"
                    },
                    send,
                );
                m.add("Back", "Return to tools", Action::Back);
                return self.display_tools(m, 0);
            }
            Action::Share(ref path, files_only) => {
                let Some(path) = path.to_str() else {
                    return;
                };
                if crate::backend::cli::check_pi_project(path).is_err()
                    || path.len() > 1024
                    || path
                        .chars()
                        .any(|c| c.is_control() || crate::config::has_bidi_control(c))
                {
                    self.ui.notify("Choose another folder");
                    return;
                }
                a.folder = Some(path.to_owned());
                a.edit = false;
                a.files_only = files_only;
            }
            Action::Terminal | Action::Edit if a.folder.is_none() => {
                return self.tool_action(0, now);
            }
            Action::Terminal => a.files_only = !a.files_only,
            Action::Edit => a.edit = !a.edit,
            Action::Web => a.web = !a.web,
            Action::Desktop => a.desktop = !a.desktop,
            Action::AutoAllow => a.auto_allow = !a.auto_allow,
            Action::Disconnect => {
                a.folder = None;
                a.edit = false;
                a.files_only = false;
            }
            Action::Done => {
                self.close_tools();
                if send {
                    self.submit_checked(now, false);
                }
                return;
            }
        }
        // Access changes invalidate the running Pi process, including its old registry.
        self.pi_saved
            .get_or_insert_with(|| self.config.provider.pi_access());
        self.reset_provider_session();
        a.apply(&mut self.config.provider);
        self.apply_ui_prefs();
        let next = if send {
            usize::MAX
        } else if matches!(action, Action::Share(..) | Action::Disconnect) {
            0
        } else {
            index
        };
        self.open_tools(now, send, next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Style;
    #[test]
    fn browsing_requires_explicit_selection_and_preserves_the_draft() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap();
        std::fs::create_dir(path.join("nested")).unwrap();
        std::os::unix::fs::symlink(&path, path.join("link")).unwrap();
        let now = Instant::now();
        let mut app = App::new(Ui::new(Style::test_default(), now));
        app.config.provider.active = ProviderKind::Pi;
        app.apply_ui_prefs();
        app.ui.insert(now, "Can you run ls?");
        app.submit(now);
        assert!(app.ui.tools_menu.is_some());
        assert!(!app.ui.chat.waiting);
        let menu = Menu::directory(path.clone(), true);
        assert!(menu.rows.iter().any(|r| r.name == "nested"));
        assert!(!menu.rows.iter().any(|r| r.name == "link"));
        let files = menu
            .actions
            .iter()
            .position(|a| matches!(a, Action::Share(_, true)))
            .unwrap();
        app.display_tools(menu, 0);
        assert!(app.ui.pi_access.folder.is_none());
        app.tool_action(files, now);
        assert_eq!(
            app.ui.pi_access.tools(),
            [
                "list",
                "read",
                "search",
                "find_files",
                "git_status",
                "git_diff"
            ]
        );
        assert_eq!(app.ui.pi_access.folder.as_deref(), path.to_str());
        assert!(!app.ui.chat.waiting);
        assert_eq!(app.ui.draft.text, "Can you run ls?");
        app.tool_action(1, now);
        assert!(app.ui.pi_access.terminal());
        app.revoke_grants();
        assert!(app.ui.pi_access.tools().is_empty());
        assert!(app.ui.tools_menu.is_none());
    }
}
