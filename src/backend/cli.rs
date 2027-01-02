// Streaming CLI backend for OpenCode, Codex, Claude, and Pi.
// Never passes auto-approve/yolo flags.
mod pi;
pub use pi::*;

use super::{EventTx, TURN_TIMEOUT};
use crate::{
    agy::Event,
    config::{ProviderConfig, ProviderKind, validate_provider_model},
};
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 1024 * 1024;
const MAX_STDERR_BYTES: usize = 4096;

pub(crate) fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

fn is_executable(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

fn find_binary_in_paths(
    name: &str,
    home: Option<&Path>,
    path_var: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    if let Some(home) = home
        && home.is_absolute()
    {
        for rel in [".local/bin", ".npm-global/bin"] {
            let candidate = home.join(rel).join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn find_binary(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path_var = std::env::var_os("PATH");
    find_binary_in_paths(name, home.as_deref(), path_var.as_deref())
}

pub(crate) fn build_command(
    provider: &ProviderConfig,
    bin_path: &Path,
    session_id: Option<&str>,
) -> Result<Command> {
    let model = provider
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(m) = model {
        validate_provider_model(m).map_err(|e| anyhow::anyhow!(e))?;
    }

    let mut cmd = Command::new(bin_path);
    crate::policy::filter_backend_env(&mut cmd);
    if provider.env_fallback
        && let Some(var) = provider.active.env_var_name()
        && let Some(val) = std::env::var_os(var)
        && !val.is_empty()
    {
        cmd.env(var, val);
    }

    cmd.current_dir(crate::agy::app_dir()?);
    match provider.active {
        ProviderKind::OpenCode => {
            cmd.args(["run", "--format", "json", "--archived"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            if let Some(sid) = session_id {
                if !is_valid_session_id(sid) {
                    bail!("Invalid OpenCode session ID");
                }
                cmd.args(["--session", sid]);
            }
        }
        ProviderKind::Codex => {
            cmd.args(["exec", "--json", "--skip-git-repo-check"]);
            cmd.args(crate::policy::cli_isolation_args(ProviderKind::Codex));
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            cmd.arg("-");
        }
        ProviderKind::Claude => {
            cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
        }
        _ => bail!(
            "{} is not a streaming CLI provider",
            provider.active.label()
        ),
    };

    Ok(cmd)
}

fn sanitize_err_with_secret(s: &str, secret: Option<&str>) -> String {
    crate::policy::redact_and_sanitize_error(s, secret, crate::policy::MAX_ERROR_CHARS)
}

fn fallback_secret_for(provider: &ProviderConfig) -> Option<Zeroizing<String>> {
    if !provider.env_fallback {
        return None;
    }
    let var = provider.active.env_var_name()?;
    let val = std::env::var(var).ok()?;
    (!val.is_empty()).then(|| Zeroizing::new(val))
}

pub(crate) fn compact_tool_target(raw: &str, max_chars: usize) -> String {
    let cleaned = crate::config::sanitize_label(raw);
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn tool_info_from_json(name: &str, val: &Value) -> Option<crate::agy::ToolInfo> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    let raw_target = val
        .pointer("/part/state/input/command")
        .or_else(|| val.pointer("/part/state/input/filePath"))
        .or_else(|| val.pointer("/part/state/input/path"))
        .or_else(|| val.pointer("/part/state/input/query"))
        .or_else(|| val.pointer("/part/state/title"))
        .or_else(|| val.pointer("/item/command"))
        .or_else(|| val.pointer("/item/changes/0/path"))
        .or_else(|| val.pointer("/item/tool"))
        .or_else(|| val.pointer("/input/command"))
        .or_else(|| val.pointer("/input/file_path"))
        .or_else(|| val.pointer("/input/path"))
        .or_else(|| val.pointer("/input/query"))
        .or_else(|| val.pointer("/input/pattern"))
        .and_then(Value::as_str)?;
    let (human_verb, human_target) = crate::agy::humanize_tool_label(name, raw_target);
    let raw_command = if !name.is_empty() {
        format!("{name} {raw_target}")
            .trim()
            .chars()
            .take(160)
            .collect()
    } else {
        raw_target.chars().take(160).collect()
    };
    Some(crate::agy::ToolInfo {
        verb: human_verb,
        target: compact_tool_target(&human_target, 48),
        raw_command,
        args_preview: val.to_string().chars().take(200).collect(),
    })
}

fn opencode_tool_failed(val: &Value) -> bool {
    let status = val
        .pointer("/part/state/status")
        .or_else(|| val.pointer("/state/status"))
        .and_then(Value::as_str);
    if matches!(status, Some("error" | "failed")) {
        return true;
    }
    val.pointer("/part/state/metadata/exit")
        .or_else(|| val.pointer("/part/state/exit_code"))
        .or_else(|| val.pointer("/state/metadata/exit"))
        .or_else(|| val.pointer("/state/exit_code"))
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
}

fn codex_item_failed(val: &Value) -> bool {
    if val
        .pointer("/item/exit_code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
    {
        return true;
    }
    matches!(
        val.pointer("/item/status").and_then(Value::as_str),
        Some("failed" | "error")
    )
}

fn parse_opencode_line_redacted(line: &str, secret: Option<&str>) -> Vec<Event> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(sid) = val
        .get("sessionID")
        .or_else(|| val.get("sessionId"))
        .or_else(|| val.get("session_id"))
        .and_then(Value::as_str)
        && is_valid_session_id(sid)
    {
        out.push(Event::Conversation(sid.to_owned()));
    }
    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "text" => {
            if let Some(text) = val
                .pointer("/part/text")
                .or_else(|| val.get("text"))
                .and_then(Value::as_str)
                && !text.is_empty()
            {
                out.push(Event::Delta(text.to_owned()));
            }
        }
        "tool_use" | "tool" | "tool_call" => {
            out.push(Event::Tool);
            let name = val
                .pointer("/part/tool")
                .or_else(|| val.get("tool"))
                .or_else(|| val.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if let Some(info) = tool_info_from_json(name, &val) {
                out.push(Event::ToolInfo(info));
            }
            if opencode_tool_failed(&val) {
                out.push(Event::ToolFailed);
            }
        }
        "error" => {
            let msg = val
                .pointer("/error/data/message")
                .or_else(|| val.pointer("/error/message"))
                .or_else(|| val.get("error"))
                .or_else(|| val.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("OpenCode error");
            out.push(Event::Failed(sanitize_err_with_secret(msg, secret)));
        }
        _ => {}
    }
    out
}

#[cfg(test)]
pub(crate) fn parse_opencode_line(line: &str) -> Vec<Event> {
    parse_opencode_line_redacted(line, None)
}

fn parse_codex_line_redacted(line: &str, secret: Option<&str>) -> Vec<Event> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "item.started" => {
            let kind = val
                .pointer("/item/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(kind, "command_execution" | "mcp_tool_call" | "file_change") {
                out.push(Event::Tool);
                if let Some(info) = tool_info_from_json(kind, &val) {
                    out.push(Event::ToolInfo(info));
                }
            }
        }
        "item.completed" => {
            let kind = val
                .pointer("/item/type")
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "agent_message" => {
                    if let Some(text) = val.pointer("/item/text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        out.push(Event::Delta(text.to_owned()));
                    }
                }
                "command_execution" | "mcp_tool_call" | "file_change"
                    if codex_item_failed(&val) =>
                {
                    out.push(Event::ToolFailed);
                }
                _ => {}
            }
        }
        "turn.failed" => {
            let msg = val
                .pointer("/error/message")
                .or_else(|| val.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex turn failed");
            out.push(Event::Failed(sanitize_err_with_secret(msg, secret)));
        }
        "error" => {
            let msg = val
                .get("message")
                .or_else(|| val.pointer("/error/message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex error");
            out.push(Event::Failed(sanitize_err_with_secret(msg, secret)));
        }
        "turn.completed" => out.push(Event::Done),
        _ => {}
    }
    out
}

#[cfg(test)]
pub(crate) fn parse_codex_line(line: &str) -> Vec<Event> {
    parse_codex_line_redacted(line, None)
}

#[derive(Default)]
struct ClaudeOutput {
    saw_text: bool,
    streamed: bool,
}

fn parse_claude_line_redacted(
    line: &str,
    state: &mut ClaudeOutput,
    secret: Option<&str>,
) -> Vec<Event> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match val.get("type").and_then(Value::as_str).unwrap_or("") {
        "assistant" => {
            let streamed = std::mem::take(&mut state.streamed);
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if !streamed
                                && let Some(text) = block.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                state.saw_text = true;
                                out.push(Event::Delta(text.to_owned()));
                            }
                        }
                        "tool_use" => {
                            out.push(Event::Tool);
                            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                            if let Some(info) = tool_info_from_json(name, block) {
                                out.push(Event::ToolInfo(info));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        "user" => {
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    if block.get("type").and_then(Value::as_str) == Some("tool_result")
                        && block.get("is_error").and_then(Value::as_bool) == Some(true)
                    {
                        out.push(Event::ToolFailed);
                    }
                }
            }
        }
        "stream_event" => {
            if let Some(text) = val.pointer("/event/delta/text").and_then(Value::as_str)
                && !text.is_empty()
            {
                state.streamed = true;
                state.saw_text = true;
                out.push(Event::Delta(text.to_owned()));
            }
        }
        "result" => {
            let is_error = val
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || val
                    .get("subtype")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "error" || s.starts_with("error_"));
            if is_error {
                let msg = val
                    .get("result")
                    .or_else(|| val.get("error"))
                    .and_then(Value::as_str)
                    .unwrap_or("Claude error");
                out.push(Event::Failed(sanitize_err_with_secret(msg, secret)));
            } else {
                if !state.saw_text
                    && let Some(text) = val.get("result").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    state.saw_text = true;
                    out.push(Event::Delta(text.to_owned()));
                }
                out.push(Event::Done);
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
fn parse_claude_line(line: &str, state: &mut ClaudeOutput) -> Vec<Event> {
    parse_claude_line_redacted(line, state, None)
}

fn write_prompt_stdin(
    child: &mut Child,
    prompt: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<()> {
    let mut stdin = child.stdin.take().context("Missing CLI stdin")?;
    fcntl_setfl(&stdin, OFlags::NONBLOCK)?;
    let bytes = prompt.as_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        if cancel.load(Ordering::Relaxed) {
            bail!("Request cancelled");
        }
        if Instant::now() >= deadline {
            bail!("Timed out sending prompt to CLI");
        }
        match stdin.write(&bytes[offset..]) {
            Ok(0) => bail!("CLI closed stdin unexpectedly"),
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.into()),
        }
    }
    drop(stdin);
    Ok(())
}

pub(crate) fn stream_turn(
    provider: &ProviderConfig,
    prompt: &str,
    session_id: Option<&str>,
    image_b64: Option<zeroize::Zeroizing<String>>,
    cancel: &AtomicBool,
    tx: &EventTx,
) -> Result<()> {
    let bin_name = provider
        .active
        .binary_name()
        .context("Missing CLI binary name")?;
    let bin_path = find_binary(bin_name)
        .with_context(|| format!("{} binary ({bin_name}) not found", provider.active.label()))?;
    if image_b64.is_some() {
        bail!(
            "{} does not support in-memory image attachments",
            provider.active.label()
        );
    }
    let fallback_secret = fallback_secret_for(provider);
    let secret = fallback_secret.as_deref().map(String::as_str);
    let mut cmd = build_command(provider, &bin_path, session_id)?;
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to launch {}", provider.active.label()))?;
    let deadline = Instant::now() + TURN_TIMEOUT;
    if let Err(e) = write_prompt_stdin(&mut child, prompt, cancel, deadline) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }

    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing CLI stdout");
        }
    };
    let mut stderr = child.stderr.take();
    if let Err(e) = fcntl_getfl(&stdout).and_then(|f| fcntl_setfl(&stdout, f | OFlags::NONBLOCK)) {
        crate::agy::terminate_group(child, true);
        return Err(e.into());
    }
    if let Some(ref e) = stderr
        && let Ok(f) = fcntl_getfl(e)
    {
        let _ = fcntl_setfl(e, f | OFlags::NONBLOCK);
    }

    let mut line_buf = Vec::new();
    let mut err_buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut last_conv: Option<String> = None;
    let mut claude = ClaudeOutput::default();
    let mut saw_delta = false;
    let mut saw_done = false;
    let mut saw_error = false;
    let mut emitted_bytes = 0usize;

    let mut handle_line = |raw_line: &str| -> bool {
        let parsed = match provider.active {
            ProviderKind::OpenCode => parse_opencode_line_redacted(raw_line, secret),
            ProviderKind::Codex => parse_codex_line_redacted(raw_line, secret),
            ProviderKind::Claude => parse_claude_line_redacted(raw_line, &mut claude, secret),
            _ => Vec::new(),
        };
        for ev in parsed {
            match ev {
                Event::Conversation(id) => {
                    if last_conv.as_deref() != Some(&id) {
                        last_conv = Some(id.clone());
                        if !tx.send(Event::Conversation(id)) {
                            return false;
                        }
                    }
                }
                Event::Delta(text) => {
                    saw_delta = true;
                    emitted_bytes = emitted_bytes.saturating_add(text.len());
                    if emitted_bytes > MAX_REPLY_BYTES {
                        saw_error = true;
                        tx.send(Event::Failed("Provider reply exceeded 1 MiB limit".into()));
                        return false;
                    }
                    if !tx.send(Event::Delta(text)) {
                        return false;
                    }
                }
                Event::Tool => {
                    if !tx.send(Event::Tool) {
                        return false;
                    }
                }
                Event::Done => {
                    saw_done = true;
                }
                Event::Failed(msg) => {
                    saw_error = true;
                    tx.send(Event::Failed(sanitize_err_with_secret(&msg, secret)));
                    return false;
                }
                other => {
                    if !tx.send(other) {
                        return false;
                    }
                }
            }
        }
        true
    };

    loop {
        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, true);
        if cancel.load(Ordering::Relaxed) {
            crate::agy::terminate_group(child, true);
            tx.send(Event::Cancelled);
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            crate::agy::terminate_group(child, true);
            bail!("{} timed out", provider.active.label());
        }
        let rem = deadline.saturating_duration_since(now);
        let ts = Timespec::try_from(rem.min(Duration::from_millis(40))).ok();
        let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => {
                crate::agy::terminate_group(child, true);
                return Err(e.into());
            }
            Ok(0) => continue,
            Ok(_) => {}
        }
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => {
                    if !line_buf.is_empty() {
                        let tail = String::from_utf8_lossy(&line_buf).into_owned();
                        line_buf.clear();
                        let _ = handle_line(&tail);
                    }
                    crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, true);
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(s)) => break s,
                            Ok(None)
                                if !cancel.load(Ordering::Relaxed) && Instant::now() < deadline =>
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            _ => {
                                crate::agy::terminate_group(child, true);
                                if cancel.load(Ordering::Relaxed) {
                                    tx.send(Event::Cancelled);
                                    return Ok(());
                                }
                                bail!("{} timed out waiting to exit", provider.active.label());
                            }
                        }
                    };
                    if cancel.load(Ordering::Relaxed) {
                        tx.send(Event::Cancelled);
                        return Ok(());
                    }
                    if saw_error {
                        return Ok(());
                    }
                    if !status.success() {
                        let err =
                            sanitize_err_with_secret(&String::from_utf8_lossy(&err_buf), secret);
                        tx.send(Event::Failed(if err.is_empty() {
                            format!("{} exited with {status}", provider.active.label())
                        } else {
                            err
                        }));
                        return Ok(());
                    }
                    if saw_done || (provider.active == ProviderKind::OpenCode && saw_delta) {
                        tx.send(Event::Done);
                    } else {
                        let err =
                            sanitize_err_with_secret(&String::from_utf8_lossy(&err_buf), secret);
                        tx.send(Event::Failed(if err.is_empty() {
                            format!(
                                "{} exited without a complete response",
                                provider.active.label()
                            )
                        } else {
                            err
                        }));
                    }
                    return Ok(());
                }
                Ok(n) => {
                    for part in chunk[..n].split_inclusive(|b| *b == b'\n') {
                        if line_buf.len().saturating_add(part.len()) > MAX_LINE_BYTES {
                            crate::agy::terminate_group(child, true);
                            bail!("Oversized CLI event line");
                        }
                        line_buf.extend_from_slice(part);
                        if part.ends_with(b"\n") {
                            let line = String::from_utf8_lossy(&line_buf).into_owned();
                            line_buf.clear();
                            if line_buf.capacity() > 64 * 1024 {
                                line_buf.shrink_to(4096);
                            }
                            if !handle_line(&line) {
                                crate::agy::terminate_group(child, true);
                                return Ok(());
                            }
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    crate::agy::terminate_group(child, true);
                    return Err(e.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN_FLAGS: &[&str] = &[
        "--auto",
        "--yolo",
        "--dangerously-bypass-approvals-and-sandbox",
        "--dangerously-skip-permissions",
    ];

    fn args_of(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn command_builders_never_pass_auto_approve_or_yolo() {
        for kind in [
            ProviderKind::OpenCode,
            ProviderKind::Codex,
            ProviderKind::Claude,
        ] {
            let cfg = ProviderConfig {
                active: kind,
                model: Some("test-model".into()),
                ..Default::default()
            };
            let cmd = build_command(&cfg, Path::new("/bin/echo"), Some("sess_1")).unwrap();
            assert_eq!(
                cmd.get_current_dir(),
                Some(crate::agy::app_dir().unwrap().as_path())
            );
            let args = args_of(&cmd);
            for flag in FORBIDDEN_FLAGS {
                assert!(
                    !args.iter().any(|a| a == flag),
                    "forbidden flag {flag} in {args:?}"
                );
            }
            match kind {
                ProviderKind::OpenCode => {
                    assert!(args.windows(2).any(|w| w == ["--session", "sess_1"]));
                }
                ProviderKind::Codex => {
                    assert!(args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
                    assert!(args.contains(&"--ephemeral".to_owned()));
                    assert_eq!(args.last().map(String::as_str), Some("-"));
                }
                ProviderKind::Claude => {
                    assert!(args.contains(&"-p".to_owned()));
                    assert!(
                        args.windows(2)
                            .any(|w| w == ["--output-format", "stream-json"])
                    );
                    assert!(args.contains(&"--verbose".to_owned()));
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn rejects_flag_injection_in_model_and_session() {
        let bad_model = ProviderConfig {
            active: ProviderKind::Codex,
            model: Some("--dangerously-bypass-approvals-and-sandbox".into()),
            ..Default::default()
        };
        assert!(build_command(&bad_model, Path::new("/bin/echo"), None).is_err());

        let oc = ProviderConfig {
            active: ProviderKind::OpenCode,
            ..Default::default()
        };
        assert!(build_command(&oc, Path::new("/bin/echo"), Some("--auto")).is_err());
    }

    #[test]
    fn opencode_jsonl_parser() {
        assert_eq!(
            parse_opencode_line(r#"{"type":"text","sessionID":"ses_abc","part":{"text":"Hello"}}"#),
            vec![
                Event::Conversation("ses_abc".into()),
                Event::Delta("Hello".into())
            ]
        );
        assert_eq!(
            parse_opencode_line(r#"{"type":"tool_use","part":{"tool":"bash"}}"#),
            vec![Event::Tool]
        );
        assert_eq!(
            parse_opencode_line(r#"{"type":"error","error":{"message":"boom"}}"#),
            vec![Event::Failed("boom".into())]
        );
        assert!(parse_opencode_line("not json").is_empty());
    }

    #[test]
    fn codex_jsonl_parser() {
        assert!(parse_codex_line(r#"{"type":"thread.started","thread_id":"thr_1"}"#).is_empty());
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done text"}}"#
            ),
            vec![Event::Delta("Done text".into())]
        );
        assert!(
            parse_codex_line(r#"{"type":"item.completed","item":{"type":"command_execution"}}"#)
                .is_empty()
        );
        assert_eq!(
            parse_codex_line(r#"{"type":"turn.failed","error":{"message":"quota"}}"#),
            vec![Event::Failed("quota".into())]
        );
        assert_eq!(
            parse_codex_line(r#"{"type":"turn.completed"}"#),
            vec![Event::Done]
        );
    }

    #[test]
    fn claude_streamed_text_is_not_repeated_by_snapshot_or_result() {
        let mut state = ClaudeOutput::default();
        assert_eq!(
            parse_claude_line(
                r#"{"type":"stream_event","event":{"delta":{"text":"Hi"}}}"#,
                &mut state
            ),
            vec![Event::Delta("Hi".into())]
        );
        assert_eq!(
            parse_claude_line(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"},{"type":"tool_use"}]}}"#,
                &mut state
            ),
            vec![Event::Tool]
        );
        assert_eq!(
            parse_claude_line(r#"{"type":"result","result":"Hi"}"#, &mut state),
            vec![Event::Done]
        );
    }

    #[test]
    fn claude_jsonl_parser() {
        let mut saw_delta = ClaudeOutput::default();
        assert!(
            parse_claude_line(r#"{"type":"system","session_id":"cl_1"}"#, &mut saw_delta)
                .is_empty()
        );
        assert_eq!(
            parse_claude_line(
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use"},{"type":"text","text":"Hi"}]}}"#,
                &mut saw_delta
            ),
            vec![Event::Tool, Event::Delta("Hi".into())]
        );
        assert!(saw_delta.saw_text);
        assert_eq!(
            parse_claude_line(
                r#"{"type":"result","subtype":"success","result":"Hi"}"#,
                &mut saw_delta
            ),
            vec![Event::Done]
        );
        let mut saw_none = ClaudeOutput::default();
        assert_eq!(
            parse_claude_line(
                r#"{"type":"result","subtype":"success","result":"Final"}"#,
                &mut saw_none
            ),
            vec![Event::Delta("Final".into()), Event::Done]
        );
        assert_eq!(
            parse_claude_line(
                r#"{"type":"result","is_error":true,"result":"unauthorized"}"#,
                &mut saw_none
            ),
            vec![Event::Failed("unauthorized".into())]
        );
        assert_eq!(
            parse_claude_line(
                r#"{"type":"result","subtype":"error_max_turns","result":"limit"}"#,
                &mut saw_none
            ),
            vec![Event::Failed("limit".into())]
        );
    }

    #[test]
    fn find_binary_ignores_relative_path_entries() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let rel_bin = tmp.path().join("fake-cli");
        std::fs::write(&rel_bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&rel_bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let abs_dir = tempfile::tempdir().unwrap();
        let abs_bin = abs_dir.path().join("fake-cli");
        std::fs::write(&abs_bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&abs_bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            find_binary_in_paths(
                "fake-cli",
                Some(Path::new("rel/home")),
                Some(std::ffi::OsStr::new("."))
            )
            .is_none()
        );
        assert_eq!(
            find_binary_in_paths(
                "fake-cli",
                Some(Path::new("rel/home")),
                Some(abs_dir.path().as_os_str())
            ),
            Some(abs_bin)
        );
    }

    #[test]
    fn opencode_error_redacts_fallback_secret_before_truncation() {
        let key = "sk-fallback-secret-0123456789-abcdef";
        let pad = "a".repeat(crate::policy::MAX_ERROR_CHARS - 8);
        let line = serde_json::json!({
            "type": "error",
            "error": { "message": format!("{pad}{key}") }
        })
        .to_string();
        let evs = parse_opencode_line_redacted(&line, Some(key));
        match evs.as_slice() {
            [Event::Failed(msg)] => {
                assert!(!msg.contains("sk-fallback"), "{msg}");
            }
            other => panic!("unexpected events: {other:?}"),
        }
    }

    #[test]
    fn codex_error_redacts_fallback_secret_before_truncation() {
        let key = "sk-codex-secret-0123456789-abcdef";
        let pad = "a".repeat(crate::policy::MAX_ERROR_CHARS - 8);
        let line = serde_json::json!({
            "type": "turn.failed",
            "error": { "message": format!("{pad}{key}") }
        })
        .to_string();
        let evs = parse_codex_line_redacted(&line, Some(key));
        match evs.as_slice() {
            [Event::Failed(msg)] => {
                assert!(!msg.contains("sk-codex"), "{msg}");
            }
            other => panic!("unexpected events: {other:?}"),
        }
    }

    #[test]
    fn claude_error_redacts_fallback_secret_before_truncation() {
        let key = "sk-claude-secret-0123456789-abcdef";
        let pad = "a".repeat(crate::policy::MAX_ERROR_CHARS - 8);
        let line = serde_json::json!({
            "type": "result",
            "is_error": true,
            "result": format!("{pad}{key}")
        })
        .to_string();
        let mut state = ClaudeOutput::default();
        let evs = parse_claude_line_redacted(&line, &mut state, Some(key));
        match evs.as_slice() {
            [Event::Failed(msg)] => {
                assert!(!msg.contains("sk-claude"), "{msg}");
            }
            other => panic!("unexpected events: {other:?}"),
        }
    }

    #[test]
    fn tool_failures_emit_tool_failed_event() {
        // Codex: item.completed never emits Event::Tool; non-zero exit or failed status emits ToolFailed.
        assert!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"type":"command_execution","exit_code":0}}"#
            )
            .is_empty()
        );
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"type":"command_execution","exit_code":1}}"#
            ),
            vec![Event::ToolFailed]
        );
        assert_eq!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"type":"mcp_tool_call","status":"failed"}}"#
            ),
            vec![Event::ToolFailed]
        );

        // Claude: user tool_result with is_error: true emits ToolFailed; false does not.
        let mut state = ClaudeOutput::default();
        assert!(
            parse_claude_line(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":false,"content":"ok"}]}}"#,
                &mut state
            )
            .is_empty()
        );
        assert_eq!(
            parse_claude_line(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"boom"}]}}"#,
                &mut state
            ),
            vec![Event::ToolFailed]
        );

        // OpenCode: tool_use with state.status error or non-zero exit code emits ToolFailed.
        assert_eq!(
            parse_opencode_line(
                r#"{"type":"tool_use","part":{"tool":"bash","state":{"status":"completed","metadata":{"exit":0}}}}"#
            ),
            vec![Event::Tool]
        );
        assert_eq!(
            parse_opencode_line(
                r#"{"type":"tool_use","part":{"tool":"bash","state":{"status":"error"}}}"#
            ),
            vec![Event::Tool, Event::ToolFailed]
        );
        assert_eq!(
            parse_opencode_line(
                r#"{"type":"tool","part":{"tool":"bash","state":{"status":"completed","metadata":{"exit":2}}}}"#
            ),
            vec![Event::Tool, Event::ToolFailed]
        );
    }
}
