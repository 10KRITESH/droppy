use super::*;
use crate::pages::{divider, row_item};
use anyhow::{Context as _, Result, ensure};
use rustix::fs::OFlags;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

const MAX_USER_LUA_BYTES: usize = 256 * 1024;
const MAX_LOG_TAIL_BYTES: usize = 4 * 1024;
const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(1);

const DEPS: [&str; 14] = [
    "agy",
    "pi",
    "claude",
    "codex",
    "opencode",
    "hyprctl",
    "grim",
    "slurp",
    "wl-copy",
    "wl-paste",
    "notify-send",
    "xdg-open",
    "curl",
    "secret-tool",
];

pub(crate) const HYPR_BLUR_RULE: &str = r#"hl.layer_rule({ name = "droppy-blur", match = { namespace = "^droppy$" }, blur = true, ignore_alpha = 0.05 })"#;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum BlurStatus {
    #[default]
    Unknown,
    Active,
    NotConfigured,
    MissingFile,
    Unreadable(String),
}

#[derive(Clone, Debug)]
pub(crate) struct DepStatus {
    pub name: &'static str,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DiagnosticsState {
    pub loaded: bool,
    pub checking: bool,
    pub refresh_pending: bool,
    pub deps: Vec<DepStatus>,
    pub blur: BlurStatus,
    pub log_tail: Option<String>,
    pub log_bytes: Option<u64>,
    pub log_error: Option<String>,
    pub model_present: bool,
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

pub(crate) fn resolve_executable(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn resolve_user_cli(name: &str) -> Option<PathBuf> {
    if let Some(found) = resolve_executable(name) {
        return Some(found);
    }
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let home = Path::new(&home);
    for rel in [".local/bin", ".npm-global/bin"] {
        let candidate = home.join(rel).join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn open_regular_readonly(path: &Path) -> Result<(File, fs::Metadata)> {
    let file = File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Not a regular file");
    Ok((file, meta))
}

fn read_file_capped(path: &Path, max_bytes: usize) -> Result<String> {
    let (file, meta) = open_regular_readonly(path)?;
    ensure!(meta.len() <= max_bytes as u64, "File exceeds size cap");
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
    ensure!(buf.len() <= max_bytes, "File exceeds size cap");
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn strip_control_chars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch == '\n' {
            out.push('\n');
        } else if ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

fn read_log_tail(path: &Path) -> Result<(Option<String>, Option<u64>)> {
    let (mut file, meta) = match open_regular_readonly(path) {
        Ok(pair) => pair,
        Err(err) => {
            if let Some(io_err) = err.downcast_ref::<std::io::Error>()
                && io_err.kind() == std::io::ErrorKind::NotFound
            {
                return Ok((None, None));
            }
            return Err(err);
        }
    };
    let len = meta.len();
    let start = len.saturating_sub(MAX_LOG_TAIL_BYTES as u64);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.take(MAX_LOG_TAIL_BYTES as u64).read_to_end(&mut buf)?;
    let slice = if start > 0 {
        let skip = buf.iter().take_while(|b| (**b & 0xC0) == 0x80).count();
        &buf[skip..]
    } else {
        buf.as_slice()
    };
    let text = strip_control_chars(&String::from_utf8_lossy(slice));
    let trimmed = text.trim_matches('\n');
    let tail = if trimmed.is_empty() {
        None
    } else if start > 0 {
        // Drop partial leading line after seeking mid-file.
        let clean = trimmed
            .split_once('\n')
            .map_or(trimmed, |(_, rest)| rest)
            .to_owned();
        Some(clean)
    } else {
        Some(trimmed.to_owned())
    };
    Ok((tail, Some(len)))
}

fn display_path(path: Option<PathBuf>, fallback: &str) -> String {
    let Some(path) = path else {
        return fallback.to_owned();
    };
    if let Some(home) = std::env::var_os("HOME").filter(|v| Path::new(v).is_absolute())
        && let Ok(rel) = path.strip_prefix(Path::new(&home))
    {
        return format!("~/{}", rel.display());
    }
    path.display().to_string()
}

fn hypr_user_lua_path_from(
    xdg: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if let Some(xdg) = xdg.filter(|v| Path::new(v).is_absolute()) {
        return Some(PathBuf::from(xdg).join("hypr/user.lua"));
    }
    let home = home.filter(|v| Path::new(v).is_absolute())?;
    Some(PathBuf::from(home).join(".config/hypr/user.lua"))
}

fn hypr_user_lua_path() -> Option<PathBuf> {
    hypr_user_lua_path_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn strip_lua_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            return &raw[..i];
        }
        i += 1;
    }
    raw
}

fn lua_has_key_bool(line: &str, key: &str, value: bool) -> bool {
    let want = if value { "true" } else { "false" };
    let mut search = line;
    while let Some(pos) = search.find(key) {
        let before_ok = pos == 0
            || !search.as_bytes()[pos - 1].is_ascii_alphanumeric()
                && search.as_bytes()[pos - 1] != b'_';
        let after = &search[pos + key.len()..];
        let trimmed = after.trim_start();
        if before_ok
            && let Some(rhs) = trimmed.strip_prefix('=')
            && let rhs = rhs.trim_start()
            && let Some(rest) = rhs.strip_prefix(want)
            && rest
                .bytes()
                .next()
                .is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'_')
        {
            return true;
        }
        search = &search[pos + key.len()..];
    }
    false
}

fn matches_droppy_namespace(line: &str) -> bool {
    let mut search = line;
    while let Some(pos) = search.find("droppy") {
        let before_ok = pos == 0
            || matches!(
                search.as_bytes()[pos - 1],
                b' ' | b'\t' | b'"' | b'\'' | b'^' | b',' | b'='
            );
        let after = search.as_bytes().get(pos + 6).copied();
        let after_ok = matches!(
            after,
            None | Some(b' ' | b'\t' | b'"' | b'\'' | b'$' | b',' | b'}' | b'-')
        );
        // Reject prefixes like "not-droppy".
        let prev = pos
            .checked_sub(1)
            .and_then(|i| search.as_bytes().get(i).copied());
        if before_ok && prev != Some(b'-') && after_ok {
            return true;
        }
        search = &search[pos + 6..];
    }
    false
}

fn detect_hypr_blur(content: &str) -> bool {
    let mut brace_depth: i32 = 0;
    let mut in_rule = false;
    let mut rule_matches_droppy = false;
    let mut rule_enables_blur = false;
    for raw in content.lines() {
        let line = strip_lua_comment(raw).trim().to_ascii_lowercase();
        if line.is_empty() {
            continue;
        }
        // Classic Hyprland syntax: `layerrule = blur, droppy` (must not be `blur = false` or `no_blur = true`).
        if line.starts_with("layerrule") && line.contains('=') {
            let rhs = line.split_once('=').map_or("", |(_, r)| r);
            if matches_droppy_namespace(rhs)
                && (rhs.split(',').any(|p| p.trim() == "blur")
                    || lua_has_key_bool(rhs, "blur", true))
                && !lua_has_key_bool(rhs, "blur", false)
                && !rhs.contains("no_blur")
            {
                return true;
            }
            continue;
        }
        // Lua `hl.layer_rule({ ... })` single-line or multi-line block with nested braces.
        if line.contains("layer_rule") {
            in_rule = true;
            brace_depth = 0;
            rule_matches_droppy = false;
            rule_enables_blur = false;
        }
        if in_rule {
            if matches_droppy_namespace(&line) {
                rule_matches_droppy = true;
            }
            if lua_has_key_bool(&line, "no_blur", true) || lua_has_key_bool(&line, "blur", false) {
                rule_enables_blur = false;
            } else if lua_has_key_bool(&line, "blur", true) {
                rule_enables_blur = true;
            }
            for ch in line.chars() {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth -= 1;
                }
            }
            if brace_depth <= 0 {
                if rule_matches_droppy && rule_enables_blur {
                    return true;
                }
                in_rule = false;
                brace_depth = 0;
                rule_matches_droppy = false;
                rule_enables_blur = false;
            }
        }
    }
    false
}

fn check_hypr_blur() -> BlurStatus {
    let Some(path) = hypr_user_lua_path() else {
        return BlurStatus::MissingFile;
    };
    match read_file_capped(&path, MAX_USER_LUA_BYTES) {
        Ok(content) => {
            if detect_hypr_blur(&content) {
                BlurStatus::Active
            } else {
                BlurStatus::NotConfigured
            }
        }
        Err(err) => {
            if let Some(io_err) = err.downcast_ref::<std::io::Error>()
                && io_err.kind() == std::io::ErrorKind::NotFound
            {
                BlurStatus::MissingFile
            } else {
                BlurStatus::Unreadable(err.to_string())
            }
        }
    }
}

fn log_path() -> Option<PathBuf> {
    Some(config::state_dir()?.join("droppy.log"))
}

fn model_path() -> Option<PathBuf> {
    Some(config::state_dir()?.join("model.json"))
}

pub(crate) fn probe_diagnostics() -> DiagnosticsState {
    let deps = DEPS
        .into_iter()
        .map(|name| {
            let found = if name == "agy" {
                resolve_user_cli(name)
            } else {
                resolve_executable(name)
            };
            DepStatus {
                name,
                path: found.map(|p| p.display().to_string()),
            }
        })
        .collect();
    let blur = check_hypr_blur();
    let (log_tail, log_bytes, log_error) = match log_path() {
        Some(path) => match read_log_tail(&path) {
            Ok((tail, bytes)) => (tail, bytes, None),
            Err(err) => (None, None, Some(err.to_string())),
        },
        None => (None, None, Some("State path unavailable".into())),
    };
    let model_present = model_path()
        .and_then(|p| fs::symlink_metadata(p).ok())
        .is_some_and(|m| m.is_file());

    DiagnosticsState {
        loaded: true,
        checking: false,
        refresh_pending: false,
        deps,
        blur,
        log_tail,
        log_bytes,
        log_error,
        model_present,
    }
}

fn copy_to_clipboard(text: &str) -> Result<()> {
    let wl_copy = resolve_executable("wl-copy").context("wl-copy not found in PATH")?;
    let mut cmd = Command::new(wl_copy);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (status, _) = crate::subproc::run_bounded(
        cmd,
        Some(text.as_bytes()),
        None,
        CLIPBOARD_TIMEOUT,
        "wl-copy timed out",
        true,
        None,
    )
    .context("Failed to launch wl-copy")?;
    if let Some(status) = status {
        ensure!(status.success(), "wl-copy exited with {status}");
    }
    Ok(())
}

fn open_config_folder() -> Result<()> {
    let path = config::config_path().context("Config path unavailable")?;
    let dir = path.parent().context("Config directory unavailable")?;
    let meta = fs::symlink_metadata(dir).context("Config folder does not exist yet")?;
    ensure!(meta.is_dir(), "Config path parent is not a directory");
    let xdg_open = resolve_executable("xdg-open").context("xdg-open not found in PATH")?;
    let mut child = Command::new(xdg_open)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Failed to launch xdg-open")?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn clear_log_file() -> Result<()> {
    let path = log_path().context("State path unavailable")?;
    let file = match File::options()
        .read(true)
        .write(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Refusing to clear non-regular log file");
    ensure!(
        meta.uid() == rustix::process::getuid().as_raw(),
        "Log file is not owned by you"
    );
    file.set_len(0)?;
    file.sync_all()?;
    Ok(())
}

fn clear_saved_model() -> Result<()> {
    let path = model_path().context("State path unavailable")?;
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file(), "Refusing to remove non-regular model file");
    ensure!(
        meta.uid() == rustix::process::getuid().as_raw(),
        "Model file is not owned by you"
    );
    fs::remove_file(&path)?;
    Ok(())
}

impl Settings {
    pub(crate) fn refresh_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.diag.checking {
            self.diag.refresh_pending = true;
            return;
        }
        self.diag.checking = true;
        self.diag.refresh_pending = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let state = crate::subproc::spawn_blocking(probe_diagnostics).await;
            let _ = this.update(cx, |s, cx| {
                let pending = s.diag.refresh_pending;
                s.diag = state;
                if pending {
                    s.refresh_diagnostics(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_diag_action<F>(&mut self, cx: &mut Context<Self>, work: F)
    where
        F: FnOnce() -> Result<String> + Send + 'static,
    {
        cx.spawn(async move |this, cx| {
            let result = crate::subproc::spawn_blocking(work).await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(msg) => s.message = msg,
                    Err(err) => s.message = format!("Couldn’t complete action · {err}"),
                }
                s.refresh_diagnostics(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn diagnostics_page(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();

        let mut deps_group = SurfaceGroup::new();
        if !self.diag.loaded {
            deps_group = deps_group.child(row_item(
                cx,
                "Checking system tools…",
                Some(
                    "Inspecting PATH, ~/.local/bin, and ~/.npm-global/bin without running a shell.",
                ),
                div(),
            ));
        } else {
            let agy_active = self.draft.provider.active == config::ProviderKind::Agy;
            for (i, dep) in self.diag.deps.iter().enumerate() {
                if i > 0 {
                    deps_group = deps_group.child(divider(cx));
                }
                let is_optional_agy = dep.name == "agy" && !agy_active;
                let badge = if dep.path.is_some() {
                    Tag::success().outline().small().child("Found")
                } else if is_optional_agy {
                    Tag::secondary().outline().small().child("Optional")
                } else {
                    Tag::warning().outline().small().child("Missing")
                };
                let path_text = match (dep.path.as_deref(), is_optional_agy) {
                    (Some(p), _) => p.to_owned(),
                    (None, true) => "Not found (optional for active provider)".to_owned(),
                    (None, false) => "Not found".to_owned(),
                };
                deps_group = deps_group.child(
                    h_flex()
                        .min_h_10()
                        .px_4()
                        .py_2()
                        .gap_3()
                        .child(
                            div()
                                .w(rems(7.5))
                                .flex_none()
                                .text_sm()
                                .font_family(theme.mono_font_family.clone())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(dep.name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(theme.muted_foreground)
                                .child(path_text),
                        )
                        .child(badge),
                );
            }
        }

        let lua_label = display_path(hypr_user_lua_path(), "~/.config/hypr/user.lua");
        let config_dir_desc = format!(
            "Open {} in your file manager.",
            display_path(
                config::config_path().and_then(|p| p.parent().map(Path::to_path_buf)),
                "~/.config/droppy",
            )
        );
        let log_file_desc = format!(
            "Truncate {} safely.",
            display_path(log_path(), "~/.local/state/droppy/droppy.log")
        );
        let model_file_desc = format!(
            "Remove {} (AGY’s saved model picker state) so AGY uses its default model.",
            display_path(model_path(), "~/.local/state/droppy/model.json")
        );
        let (blur_desc, blur_tag) = match &self.diag.blur {
            BlurStatus::Unknown => (
                format!("Checking {lua_label}…"),
                Tag::secondary().outline().small().child("Checking"),
            ),
            BlurStatus::Active => (
                "A droppy blur layer rule was detected in user.lua.".to_owned(),
                Tag::success().outline().small().child("Active"),
            ),
            BlurStatus::NotConfigured => (
                format!("No droppy blur layer rule found in {lua_label}."),
                Tag::warning().outline().small().child("Not configured"),
            ),
            BlurStatus::MissingFile => (
                format!("{lua_label} was not found."),
                Tag::warning().outline().small().child("Not configured"),
            ),
            BlurStatus::Unreadable(reason) => (
                format!("Could not read user.lua ({reason})."),
                Tag::warning().outline().small().child("Unreadable"),
            ),
        };

        let blur_group = SurfaceGroup::new()
            .child(
                form_row()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child("Layer rule"),
                                    )
                                    .child(blur_tag),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(blur_desc),
                            ),
                    )
                    .child(
                        Button::new("copy-hypr-rule")
                            .outline()
                            .small()
                            .icon(Icon::new(IconName::Copy).small())
                            .label("Copy rule")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.run_diag_action(cx, || {
                                    copy_to_clipboard(HYPR_BLUR_RULE)?;
                                    Ok("Copied Hyprland blur rule".into())
                                });
                            })),
                    ),
            )
            .child(divider(cx))
            .child(
                div()
                    .px_4()
                    .py_2p5()
                    .bg(theme.muted)
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(HYPR_BLUR_RULE),
            );

        let log_size_desc = match self.diag.log_bytes {
            Some(bytes) if bytes > 0 => format!("Truncate droppy.log ({bytes} bytes)."),
            _ => "droppy.log is empty or not created yet.".to_owned(),
        };

        let reset_control = if self.reset_confirm {
            h_flex()
                .gap_2()
                .child(
                    Button::new("cancel-reset-all")
                        .ghost()
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.reset_confirm = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("confirm-reset-all")
                        .danger()
                        .small()
                        .label("Confirm reset")
                        .disabled(self.load_error.is_some() || self.saving)
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.reset_confirm = false;
                            s.push_undo();
                            s.message = "Defaults staged — click Apply to save".into();
                            s.replace_draft(Config::default(), window, cx);
                            cx.notify();
                        })),
                )
        } else {
            h_flex().child(
                Button::new("reset-all-defaults")
                    .outline()
                    .small()
                    .label("Reset all?")
                    .disabled(self.load_error.is_some() || self.saving)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.reset_confirm = true;
                        cx.notify();
                    })),
            )
        };

        let maintenance = SurfaceGroup::new()
            .child(row_item(
                cx,
                "Config folder",
                Some(config_dir_desc.as_str()),
                Button::new("open-config-dir")
                    .outline()
                    .small()
                    .icon(Icon::new(IconName::FolderOpen).small())
                    .label("Open")
                    .accessibility_label("Open config folder")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.run_diag_action(cx, || {
                            open_config_folder()?;
                            Ok("Opened config folder".into())
                        });
                    })),
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Copy config TOML",
                Some("Copy the current settings draft to the clipboard."),
                Button::new("copy-config-toml")
                    .outline()
                    .small()
                    .icon(Icon::new(IconName::Copy).small())
                    .label("Copy")
                    .on_click(cx.listener(|s, _, _, cx| {
                        match toml::to_string_pretty(&s.draft.editable()) {
                            Ok(text) => s.run_diag_action(cx, move || {
                                copy_to_clipboard(&text)?;
                                Ok("Copied config TOML".into())
                            }),
                            Err(err) => {
                                s.message = format!("Couldn’t serialize config: {err}");
                                cx.notify();
                            }
                        }
                    })),
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Clear logs",
                Some(log_file_desc.as_str()),
                if self.clear_logs_confirm {
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("cancel-clear-logs")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .accessibility_label("Cancel clearing logs")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.clear_logs_confirm = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("confirm-clear-logs")
                                .danger()
                                .small()
                                .label("Confirm clear")
                                .accessibility_label("Confirm clearing log file")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.clear_logs_confirm = false;
                                    s.run_diag_action(cx, || {
                                        clear_log_file()?;
                                        Ok("Cleared droppy.log".into())
                                    });
                                })),
                        )
                } else {
                    h_flex().gap_2().child(hint(cx, log_size_desc)).child(
                        Button::new("clear-logs")
                            .outline()
                            .small()
                            .icon(Icon::new(IconName::Trash).small())
                            .label("Clear")
                            .accessibility_label("Clear log file")
                            .disabled(self.diag.log_bytes.is_none_or(|b| b == 0))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.clear_logs_confirm = true;
                                cx.notify();
                            })),
                    )
                },
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Clear saved model",
                Some(model_file_desc.as_str()),
                if self.clear_model_confirm {
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("cancel-clear-model")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .accessibility_label("Cancel clearing saved model")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.clear_model_confirm = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("confirm-clear-model")
                                .danger()
                                .small()
                                .label("Confirm clear")
                                .accessibility_label("Confirm clearing saved model")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.clear_model_confirm = false;
                                    s.run_diag_action(cx, || {
                                        clear_saved_model()?;
                                        Ok("Cleared saved model".into())
                                    });
                                })),
                        )
                } else {
                    h_flex().child(
                        Button::new("clear-model")
                            .outline()
                            .small()
                            .label("Clear")
                            .accessibility_label("Clear saved model")
                            .disabled(!self.diag.model_present)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.clear_model_confirm = true;
                                cx.notify();
                            })),
                    )
                },
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Restore defaults",
                Some(if self.load_error.is_some() {
                    "Disabled while config.toml is invalid so your file is never overwritten."
                } else {
                    "Stages default values without touching disk until you click Apply."
                }),
                reset_control,
            ));

        let log_body = if let Some(err) = &self.diag.log_error {
            format!("Unable to read log: {err}")
        } else if let Some(tail) = &self.diag.log_tail {
            tail.clone()
        } else {
            "No log entries yet.".to_owned()
        };

        let log_box = SurfaceGroup::new().child(
            div()
                .w_full()
                .px_4()
                .py_3()
                .bg(theme.muted)
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(if self.diag.log_tail.is_some() {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(log_body),
        );

        v_flex()
            .gap_5()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Dependencies"))
                            .child(
                                Button::new("refresh-diagnostics")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(IconName::RefreshCw).small())
                                    .label(if self.diag.checking {
                                        "Checking…"
                                    } else {
                                        "Refresh"
                                    })
                                    .disabled(self.diag.checking)
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.refresh_diagnostics(cx);
                                    })),
                            ),
                    )
                    .child(deps_group),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Hyprland blur"))
                    .child(blur_group),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Maintenance"))
                    .child(maintenance),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(SectionHeader::new("Recent log tail"))
                            .child(hint(cx, "Last 4 KiB · control chars stripped")),
                    )
                    .child(log_box),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{HYPR_BLUR_RULE, detect_hypr_blur};

    #[test]
    fn detect_hypr_blur_avoids_false_positives() {
        assert!(!detect_hypr_blur("local note = 'droppy blur'"));
        assert!(!detect_hypr_blur(
            "hl.layer_rule({ name = 'droppy-blur', match = { namespace = '^droppy$' }, blur = false })"
        ));
        assert!(detect_hypr_blur(HYPR_BLUR_RULE));
        assert!(detect_hypr_blur("layerrule = blur, droppy"));
        assert!(detect_hypr_blur(
            "hl.layer_rule({\n  match = { namespace = '^droppy$' },\n  blur = true,\n})"
        ));
        // DRP-077: no_blur = true, '--' inside quoted strings, unrelated names, relative HOME.
        assert!(!detect_hypr_blur(
            "hl.layer_rule({ name = 'droppy-blur', match = { namespace = '^droppy$' }, no_blur = true })"
        ));
        assert!(!detect_hypr_blur("layerrule = no_blur = true, droppy"));
        assert!(detect_hypr_blur(
            r#"hl.layer_rule({ name = "droppy--test", match = { namespace = "^droppy$" }, blur = true })"#
        ));
        assert!(!detect_hypr_blur(
            r#"hl.layer_rule({ name = "not-droppy", match = { namespace = "not-droppy" }, blur = true })"#
        ));
        assert!(
            super::hypr_user_lua_path_from(None, Some(std::ffi::OsStr::new("relative/home")))
                .is_none()
        );
        assert!(
            super::hypr_user_lua_path_from(None, Some(std::ffi::OsStr::new("/home/test")))
                .is_some()
        );
    }
}
