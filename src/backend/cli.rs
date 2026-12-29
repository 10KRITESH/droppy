// Streaming CLI backend for OpenCode, Codex, and Claude.
// Never passes auto-approve/yolo flags.
use super::{EventTx, TURN_TIMEOUT};
use crate::{
    agy::Event,
    config::{ProviderConfig, ProviderKind, validate_provider_model},
};
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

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
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

pub fn find_binary(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return None;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = Path::new(&home);
        for rel in [".local/bin", ".npm-global/bin"] {
            let candidate = home.join(rel).join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() {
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

const DROPPY_CHAT_AGENT: &str = include_str!("../../.agents/agents/droppy-chat.md");

fn pi_system_prompt() -> &'static str {
    let body = DROPPY_CHAT_AGENT
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n").map(|(_, after)| after))
        .unwrap_or(DROPPY_CHAT_AGENT)
        .trim();
    body.strip_prefix("# System prompt")
        .map(str::trim_start)
        .unwrap_or(body)
}

pub(crate) fn build_command(
    provider: &ProviderConfig,
    bin_path: &Path,
    prompt: &str,
    session_id: Option<&str>,
) -> Result<(Command, Option<String>)> {
    let model = provider
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(m) = model {
        validate_provider_model(m).map_err(|e| anyhow::anyhow!(e))?;
    }

    let mut cmd = Command::new(bin_path);
    crate::agy::filter_env(&mut cmd);
    if provider.env_fallback
        && let Some(var) = provider.active.env_var_name()
        && let Some(val) = std::env::var_os(var)
        && !val.is_empty()
    {
        cmd.env(var, val);
    }

    let stdin_prompt = match provider.active {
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
            cmd.arg("--").arg(prompt);
            None
        }
        ProviderKind::Codex => {
            cmd.args([
                "exec",
                "--json",
                "--ephemeral",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
            ]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            cmd.arg("-");
            Some(prompt.to_owned())
        }
        ProviderKind::Claude => {
            cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            Some(prompt.to_owned())
        }
        ProviderKind::Pi => {
            cmd.args([
                "--mode",
                "json",
                "--no-session",
                "--no-skills",
                "--no-context-files",
                "--system-prompt",
                pi_system_prompt(),
                "--print",
            ]);
            if let Some(m) = model {
                cmd.args(["--model", m]);
            }
            Some(prompt.to_owned())
        }
        _ => bail!(
            "{} is not a streaming CLI provider",
            provider.active.label()
        ),
    };

    Ok((cmd, stdin_prompt))
}

fn sanitize_err(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(240)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(crate) fn parse_opencode_line(line: &str) -> Vec<Event> {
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
        "tool_use" | "tool" | "tool_call" => out.push(Event::Tool),
        "error" => {
            let msg = val
                .pointer("/error/data/message")
                .or_else(|| val.pointer("/error/message"))
                .or_else(|| val.get("error"))
                .or_else(|| val.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("OpenCode error");
            out.push(Event::Failed(sanitize_err(msg)));
        }
        _ => {}
    }
    out
}

pub(crate) fn parse_codex_line(line: &str) -> Vec<Event> {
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
                "command_execution" | "mcp_tool_call" | "file_change" => {
                    out.push(Event::Tool);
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
            out.push(Event::Failed(sanitize_err(msg)));
        }
        "error" => {
            let msg = val
                .get("message")
                .or_else(|| val.pointer("/error/message"))
                .and_then(Value::as_str)
                .unwrap_or("Codex error");
            out.push(Event::Failed(sanitize_err(msg)));
        }
        "turn.completed" => out.push(Event::Done),
        _ => {}
    }
    out
}

pub(crate) fn parse_claude_line(line: &str, saw_delta: &mut bool) -> Vec<Event> {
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
            if let Some(blocks) = val.pointer("/message/content").and_then(Value::as_array) {
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                *saw_delta = true;
                                out.push(Event::Delta(text.to_owned()));
                            }
                        }
                        "tool_use" => out.push(Event::Tool),
                        _ => {}
                    }
                }
            }
        }
        "stream_event" => {
            if let Some(text) = val.pointer("/event/delta/text").and_then(Value::as_str)
                && !text.is_empty()
            {
                *saw_delta = true;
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
                out.push(Event::Failed(sanitize_err(msg)));
            } else {
                if !*saw_delta
                    && let Some(text) = val.get("result").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    *saw_delta = true;
                    out.push(Event::Delta(text.to_owned()));
                }
                out.push(Event::Done);
            }
        }
        _ => {}
    }
    out
}

fn write_stdin_keep_open(
    child: &mut Child,
    prompt: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<std::process::ChildStdin> {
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
    Ok(stdin)
}

fn write_prompt_stdin(
    child: &mut Child,
    prompt: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<()> {
    let stdin = write_stdin_keep_open(child, prompt, cancel, deadline)?;
    drop(stdin);
    Ok(())
}

pub(crate) fn parse_pi_line(line: &str, saw_delta: &mut bool) -> Vec<Event> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    let mut out = Vec::new();
    match kind {
        "message_update" => {
            if let Some(ev) = val.get("assistantMessageEvent") {
                match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(text) = ev.get("delta").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            *saw_delta = true;
                            out.push(Event::Delta(text.to_owned()));
                        }
                    }
                    "error" => {
                        let msg = ev
                            .get("error")
                            .and_then(|e| {
                                e.as_str()
                                    .or_else(|| e.get("errorMessage").and_then(Value::as_str))
                                    .or_else(|| e.get("message").and_then(Value::as_str))
                            })
                            .unwrap_or("Pi stream error");
                        out.push(Event::Failed(sanitize_err(msg)));
                    }
                    _ => {}
                }
            }
        }
        "tool_execution_start" => out.push(Event::Tool),
        "auto_retry_end" => {
            if val.get("success").and_then(Value::as_bool) == Some(false) {
                let msg = val
                    .get("finalError")
                    .and_then(Value::as_str)
                    .unwrap_or("Pi request failed after retries");
                out.push(Event::Failed(sanitize_err(msg)));
            }
        }
        "message_end" => {
            if let Some(msg) = val.get("message")
                && msg.get("role").and_then(Value::as_str) == Some("assistant")
            {
                let stop_reason = msg.get("stopReason").and_then(Value::as_str).unwrap_or("");
                if matches!(stop_reason, "error" | "aborted") {
                    let err = msg.get("errorMessage").and_then(Value::as_str).unwrap_or(
                        if stop_reason == "aborted" {
                            "Pi aborted the turn"
                        } else {
                            "Pi error"
                        },
                    );
                    out.push(Event::Failed(sanitize_err(err)));
                } else if !*saw_delta
                    && let Some(blocks) = msg.get("content").and_then(Value::as_array)
                {
                    for block in blocks {
                        if block.get("type").and_then(Value::as_str) == Some("text")
                            && let Some(text) = block.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            *saw_delta = true;
                            out.push(Event::Delta(text.to_owned()));
                        }
                    }
                }
            }
        }
        "response" => {
            if val.get("success").and_then(Value::as_bool) == Some(false) {
                let msg = val
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Pi command failed");
                out.push(Event::Failed(sanitize_err(msg)));
            } else if val.pointer("/data/disposition").and_then(Value::as_str) == Some("handled") {
                out.push(Event::Done);
            }
        }
        "agent_settled" => {
            if val.get("aborted").and_then(Value::as_bool) == Some(true) {
                out.push(Event::Failed("Pi aborted the turn".into()));
            } else {
                out.push(Event::Done);
            }
        }
        _ => {}
    }
    out
}

fn build_pi_rpc_command(
    provider: &ProviderConfig,
    bin_path: &Path,
    prompt: &str,
    image_b64: zeroize::Zeroizing<String>,
) -> Result<(Command, zeroize::Zeroizing<String>)> {
    let model = provider
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(m) = model {
        validate_provider_model(m).map_err(|e| anyhow::anyhow!(e))?;
    }
    let mut cmd = Command::new(bin_path);
    crate::agy::filter_env(&mut cmd);
    if provider.env_fallback
        && let Some(var) = provider.active.env_var_name()
        && let Some(val) = std::env::var_os(var)
        && !val.is_empty()
    {
        cmd.env(var, val);
    }
    cmd.args(["--mode", "rpc", "--no-session"]);
    if let Some(m) = model {
        cmd.args(["--model", m]);
    }
    let mut payload = zeroize::Zeroizing::new(serde_json::to_string(&serde_json::json!({
        "id": "droppy-1",
        "type": "prompt",
        "message": prompt,
        "images": [{
            "type": "image",
            "data": image_b64.as_str(),
            "mimeType": "image/jpeg"
        }]
    }))?);
    drop(image_b64);
    payload.push('\n');
    Ok((cmd, payload))
}

fn format_pi_prompt(
    req_id: u64,
    prompt: &str,
    image_b64: Option<zeroize::Zeroizing<String>>,
) -> Result<zeroize::Zeroizing<String>> {
    let id = format!("droppy-{req_id}");
    let body = match image_b64 {
        Some(img) => {
            let value = serde_json::json!({
                "id": id,
                "type": "prompt",
                "message": prompt,
                "images": [{
                    "type": "image",
                    "data": img.as_str(),
                    "mimeType": "image/jpeg"
                }]
            });
            drop(img);
            value
        }
        None => serde_json::json!({
            "id": id,
            "type": "prompt",
            "message": prompt
        }),
    };
    let mut payload = zeroize::Zeroizing::new(serde_json::to_string(&body)?);
    payload.push('\n');
    Ok(payload)
}

/// Persistent `pi --mode rpc --no-session` session keeping real multi-turn
/// context in Pi across messages (both text and in-memory images).
pub struct PiJob {
    wakeup: std::os::unix::net::UnixStream,
    stdin: Option<std::process::ChildStdin>,
    child: Option<Child>,
    rx: std::sync::mpsc::Receiver<Event>,
    cancel: std::sync::Arc<AtomicBool>,
    reader: Option<std::thread::JoinHandle<()>>,
    active: bool,
    turn_deadline: Option<Instant>,
    req_seq: u64,
}

impl PiJob {
    pub fn start(provider: &ProviderConfig) -> Result<Self> {
        use std::os::unix::net::UnixStream;
        use std::sync::{Arc, mpsc};

        provider.valid().map_err(|e| anyhow::anyhow!(e))?;
        let bin_name = provider
            .active
            .binary_name()
            .context("Missing CLI binary name")?;
        let bin_path = find_binary(bin_name).with_context(|| {
            format!("{} binary ({bin_name}) not found", provider.active.label())
        })?;
        let model = provider
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(m) = model {
            validate_provider_model(m).map_err(|e| anyhow::anyhow!(e))?;
        }
        let mut cmd = Command::new(bin_path);
        crate::agy::filter_env(&mut cmd);
        if provider.env_fallback
            && let Some(var) = provider.active.env_var_name()
            && let Some(val) = std::env::var_os(var)
            && !val.is_empty()
        {
            cmd.env(var, val);
        }
        cmd.args([
            "--mode",
            "rpc",
            "--no-session",
            "--no-skills",
            "--no-context-files",
            "--system-prompt",
            pi_system_prompt(),
        ]);
        if let Some(m) = model {
            cmd.args(["--model", m]);
        }
        cmd.process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().context("Failed to launch Pi")?;
        let stdin = match child.stdin.take() {
            Some(s) => s,
            None => {
                crate::agy::terminate_group(child, true);
                bail!("Missing Pi stdin");
            }
        };
        if let Err(e) = fcntl_setfl(&stdin, OFlags::NONBLOCK) {
            drop(stdin);
            crate::agy::terminate_group(child, true);
            return Err(e.into());
        }
        let mut stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                drop(stdin);
                crate::agy::terminate_group(child, true);
                bail!("Missing Pi stdout");
            }
        };
        if let Err(e) = fcntl_setfl(&stdout, OFlags::NONBLOCK) {
            drop(stdin);
            crate::agy::terminate_group(child, true);
            return Err(e.into());
        }
        let mut stderr = child.stderr.take();
        if let Some(ref e) = stderr {
            let _ = fcntl_setfl(e, OFlags::NONBLOCK);
        }

        let (wakeup, wakeup_tx) = UnixStream::pair()?;
        wakeup.set_nonblocking(true)?;
        wakeup_tx.set_nonblocking(true)?;
        let (tx, rx) = mpsc::sync_channel(super::EVENT_CHANNEL_CAP);
        let cancel = Arc::new(AtomicBool::new(false));
        let event_tx = EventTx {
            tx,
            wakeup: wakeup_tx,
            cancel: Arc::clone(&cancel),
        };
        let reader_cancel = Arc::clone(&cancel);
        let reader = match std::thread::Builder::new()
            .name("droppy-pi-rpc".into())
            .spawn(move || {
                let mut line_buf = Vec::new();
                let mut err_buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let mut saw_delta = false;
                let mut emitted_bytes = 0usize;

                let mut dispatch = |raw_line: &str| -> bool {
                    for ev in parse_pi_line(raw_line, &mut saw_delta) {
                        match ev {
                            Event::Delta(text) => {
                                emitted_bytes = emitted_bytes.saturating_add(text.len());
                                if emitted_bytes > MAX_REPLY_BYTES {
                                    event_tx.send(Event::Failed(
                                        "Provider reply exceeded 1 MiB limit".into(),
                                    ));
                                    return false;
                                }
                                if !event_tx.send(Event::Delta(text)) {
                                    return false;
                                }
                            }
                            Event::Done => {
                                saw_delta = false;
                                emitted_bytes = 0;
                                if !event_tx.send(Event::Done) {
                                    return false;
                                }
                            }
                            other => {
                                if !event_tx.send(other) {
                                    return false;
                                }
                            }
                        }
                    }
                    true
                };

                loop {
                    crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, true);
                    if reader_cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let ts = Timespec::try_from(Duration::from_millis(40)).ok();
                    let mut fds = [PollFd::new(&stdout, PollFlags::IN)];
                    match poll(&mut fds, ts.as_ref()) {
                        Err(rustix::io::Errno::INTR) => continue,
                        Err(_) | Ok(0) => continue,
                        Ok(_) => {}
                    }
                    loop {
                        match stdout.read(&mut chunk) {
                            Ok(0) => {
                                if !line_buf.is_empty() {
                                    let tail = String::from_utf8_lossy(&line_buf).into_owned();
                                    line_buf.clear();
                                    let _ = dispatch(&tail);
                                }
                                crate::agy::drain_pipe(
                                    &mut stderr,
                                    &mut err_buf,
                                    MAX_STDERR_BYTES,
                                    true,
                                );
                                if !reader_cancel.load(Ordering::Acquire) {
                                    let err = sanitize_err(&String::from_utf8_lossy(&err_buf));
                                    event_tx.send(Event::End(if err.is_empty() {
                                        "Pi session exited unexpectedly".into()
                                    } else {
                                        err
                                    }));
                                }
                                return;
                            }
                            Ok(n) => {
                                for part in chunk[..n].split_inclusive(|b| *b == b'\n') {
                                    if line_buf.len().saturating_add(part.len()) > MAX_LINE_BYTES {
                                        event_tx
                                            .send(Event::Failed("Oversized Pi event line".into()));
                                        return;
                                    }
                                    line_buf.extend_from_slice(part);
                                    if part.ends_with(b"\n") {
                                        let line = String::from_utf8_lossy(&line_buf).into_owned();
                                        line_buf.clear();
                                        if line_buf.capacity() > 64 * 1024 {
                                            line_buf.shrink_to(4096);
                                        }
                                        if !dispatch(&line) {
                                            return;
                                        }
                                    }
                                }
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) => {
                                if !reader_cancel.load(Ordering::Acquire) {
                                    event_tx.send(Event::End(format!("Pi read error: {e}")));
                                }
                                return;
                            }
                        }
                    }
                }
            }) {
            Ok(h) => h,
            Err(e) => {
                drop(stdin);
                crate::agy::terminate_group(child, true);
                return Err(e.into());
            }
        };

        Ok(Self {
            wakeup,
            stdin: Some(stdin),
            child: Some(child),
            rx,
            cancel,
            reader: Some(reader),
            active: false,
            turn_deadline: None,
            req_seq: 0,
        })
    }

    pub fn send_inner(
        &mut self,
        prompt: &str,
        image_b64: Option<zeroize::Zeroizing<String>>,
    ) -> Result<()> {
        if self.active {
            bail!("A turn is already in progress");
        }
        let stdin = self.stdin.as_mut().context("Pi session is closed")?;
        self.req_seq = self.req_seq.wrapping_add(1);
        let payload = format_pi_prompt(self.req_seq, prompt, image_b64)?;
        let bytes = payload.as_bytes();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut offset = 0;
        while offset < bytes.len() {
            if self.cancel.load(Ordering::Acquire) {
                bail!("Request cancelled");
            }
            if Instant::now() >= deadline {
                bail!("Timed out sending prompt to Pi");
            }
            match stdin.write(&bytes[offset..]) {
                Ok(0) => bail!("Pi closed stdin unexpectedly"),
                Ok(n) => offset += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.into()),
            }
        }
        drop(payload);
        self.active = true;
        self.turn_deadline = Some(Instant::now() + TURN_TIMEOUT);
        Ok(())
    }

    pub fn read(&mut self) -> Vec<Event> {
        let mut buf = [0u8; 64];
        loop {
            match self.wakeup.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        let mut events = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(ev) => {
                    if matches!(
                        ev,
                        Event::Done | Event::Cancelled | Event::Failed(_) | Event::End(_)
                    ) {
                        self.active = false;
                        self.turn_deadline = None;
                    }
                    events.push(ev);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.active {
                        self.active = false;
                        self.turn_deadline = None;
                        events.push(Event::End("Pi session closed unexpectedly.".into()));
                    }
                    break;
                }
            }
        }
        if self.active && self.turn_deadline.is_some_and(|d| Instant::now() >= d) {
            self.active = false;
            self.turn_deadline = None;
            self.cancel.store(true, Ordering::Release);
            events.push(Event::Failed("Pi timed out".into()));
        }
        events
    }

    pub fn timeout(&self) -> Option<Duration> {
        self.turn_deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    pub fn poll_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.wakeup.as_fd()
    }

    pub fn shutdown(mut self) {
        self.cancel.store(true, Ordering::Release);
        drop(self.stdin.take());
        if let Some(child) = self.child.take() {
            crate::agy::terminate_group(child, true);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    pub fn kill_async(self) {
        // If spawning fails, `self` is dropped here and `Drop` runs the same cleanup.
        let _ = std::thread::Builder::new()
            .name("droppy-stop".into())
            .spawn(move || self.shutdown());
    }
}

impl Drop for PiJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        drop(self.stdin.take());
        if let Some(child) = self.child.take() {
            crate::agy::terminate_group(child, true);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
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
    let (mut cmd, stdin_prompt, pi_rpc_mode) = match (provider.active, image_b64) {
        (ProviderKind::Pi, Some(img)) => {
            let (cmd, payload) = build_pi_rpc_command(provider, &bin_path, prompt, img)?;
            (cmd, Some(payload), true)
        }
        (_, None) => {
            let (cmd, stdin) = build_command(provider, &bin_path, prompt, session_id)?;
            (cmd, stdin.map(zeroize::Zeroizing::new), false)
        }
        (_, Some(_)) => bail!(
            "{} does not support in-memory image attachments",
            provider.active.label()
        ),
    };
    cmd.process_group(0)
        .stdin(if stdin_prompt.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to launch {}", provider.active.label()))?;
    let deadline = Instant::now() + TURN_TIMEOUT;
    // Pi RPC shuts down on stdin EOF, so keep stdin open until `agent_settled` arrives.
    let mut keep_stdin: Option<std::process::ChildStdin> = if let Some(text) = stdin_prompt {
        let res = if pi_rpc_mode {
            write_stdin_keep_open(&mut child, text.as_str(), cancel, deadline).map(Some)
        } else {
            write_prompt_stdin(&mut child, text.as_str(), cancel, deadline).map(|()| None)
        };
        drop(text);
        match res {
            Ok(handle) => handle,
            Err(e) => {
                crate::agy::terminate_group(child, true);
                return Err(e);
            }
        }
    } else {
        None
    };

    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing CLI stdout");
        }
    };
    let mut stderr = child.stderr.take();
    if let Err(e) = fcntl_setfl(&stdout, OFlags::NONBLOCK) {
        crate::agy::terminate_group(child, true);
        return Err(e.into());
    }
    if let Some(ref e) = stderr {
        let _ = fcntl_setfl(e, OFlags::NONBLOCK);
    }

    let mut line_buf = Vec::new();
    let mut err_buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut last_conv: Option<String> = None;
    let mut saw_delta = false;
    let mut saw_done = false;
    let mut saw_error = false;
    let mut emitted_bytes = 0usize;

    let mut handle_line = |raw_line: &str| -> bool {
        let parsed = match provider.active {
            ProviderKind::OpenCode => parse_opencode_line(raw_line),
            ProviderKind::Codex => parse_codex_line(raw_line),
            ProviderKind::Claude => parse_claude_line(raw_line, &mut saw_delta),
            ProviderKind::Pi => parse_pi_line(raw_line, &mut saw_delta),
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
                    // Close Pi RPC stdin only after agent_settled so it shuts down cleanly.
                    drop(keep_stdin.take());
                }
                Event::Failed(msg) => {
                    saw_error = true;
                    tx.send(Event::Failed(msg));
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
                        let err = sanitize_err(&String::from_utf8_lossy(&err_buf));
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
                        let err = sanitize_err(&String::from_utf8_lossy(&err_buf));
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
            ProviderKind::Pi,
        ] {
            let cfg = ProviderConfig {
                active: kind,
                model: Some("test-model".into()),
                ..Default::default()
            };
            let (cmd, stdin) =
                build_command(&cfg, Path::new("/bin/echo"), "--yolo hello", Some("sess_1"))
                    .unwrap();
            let args = args_of(&cmd);
            for flag in FORBIDDEN_FLAGS {
                assert!(
                    !args.iter().any(|a| a == flag),
                    "forbidden flag {flag} in {args:?}"
                );
            }
            match kind {
                ProviderKind::OpenCode => {
                    assert!(stdin.is_none());
                    assert!(args.windows(2).any(|w| w == ["--session", "sess_1"]));
                    assert!(args.windows(2).any(|w| w == ["--", "--yolo hello"]));
                }
                ProviderKind::Codex => {
                    assert_eq!(stdin.as_deref(), Some("--yolo hello"));
                    assert!(args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
                    assert!(args.contains(&"--ephemeral".to_owned()));
                    assert_eq!(args.last().map(String::as_str), Some("-"));
                }
                ProviderKind::Claude => {
                    assert_eq!(stdin.as_deref(), Some("--yolo hello"));
                    assert!(args.contains(&"-p".to_owned()));
                    assert!(
                        args.windows(2)
                            .any(|w| w == ["--output-format", "stream-json"])
                    );
                    assert!(args.contains(&"--verbose".to_owned()));
                }
                ProviderKind::Pi => {
                    assert_eq!(stdin.as_deref(), Some("--yolo hello"));
                    assert!(args.windows(2).any(|w| w == ["--mode", "json"]));
                    assert!(args.contains(&"--no-session".to_owned()));
                    assert!(args.contains(&"--print".to_owned()));
                    assert!(args.windows(2).any(|w| w == ["--model", "test-model"]));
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
        assert!(build_command(&bad_model, Path::new("/bin/echo"), "hi", None).is_err());

        let oc = ProviderConfig {
            active: ProviderKind::OpenCode,
            ..Default::default()
        };
        assert!(build_command(&oc, Path::new("/bin/echo"), "hi", Some("--auto")).is_err());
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
        assert_eq!(
            parse_codex_line(r#"{"type":"item.completed","item":{"type":"command_execution"}}"#),
            vec![Event::Tool]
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
    fn claude_jsonl_parser() {
        let mut saw_delta = false;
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
        assert!(saw_delta);
        assert_eq!(
            parse_claude_line(
                r#"{"type":"result","subtype":"success","result":"Hi"}"#,
                &mut saw_delta
            ),
            vec![Event::Done]
        );
        let mut saw_none = false;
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
    fn pi_jsonl_parser() {
        let mut saw_delta = false;
        assert!(
            parse_pi_line(
                r#"{"type":"session","version":3,"id":"p1"}"#,
                &mut saw_delta
            )
            .is_empty()
        );
        assert_eq!(
            parse_pi_line(
                r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash"}"#,
                &mut saw_delta
            ),
            vec![Event::Tool]
        );
        assert_eq!(
            parse_pi_line(
                r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hi "}}"#,
                &mut saw_delta
            ),
            vec![Event::Delta("Hi ".into())]
        );
        assert!(saw_delta);
        assert_eq!(
            parse_pi_line(
                r#"{"type":"agent_settled","aborted":false}"#,
                &mut saw_delta
            ),
            vec![Event::Done]
        );

        let mut saw_none = false;
        assert_eq!(
            parse_pi_line(
                r#"{"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"Final"}]}}"#,
                &mut saw_none
            ),
            vec![Event::Delta("Final".into())]
        );
        assert_eq!(
            parse_pi_line(
                r#"{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"rate limited"}}"#,
                &mut saw_none
            ),
            vec![Event::Failed("rate limited".into())]
        );
        assert_eq!(
            parse_pi_line(r#"{"type":"agent_settled","aborted":true}"#, &mut saw_none),
            vec![Event::Failed("Pi aborted the turn".into())]
        );
        assert_eq!(
            parse_pi_line(
                r#"{"id":"droppy-1","type":"response","command":"prompt","success":false,"error":"bad image"}"#,
                &mut saw_none
            ),
            vec![Event::Failed("bad image".into())]
        );
        assert_eq!(
            parse_pi_line(
                r#"{"id":"droppy-1","type":"response","command":"prompt","success":true,"data":{"disposition":"handled"}}"#,
                &mut saw_none
            ),
            vec![Event::Done]
        );
    }

    #[test]
    fn pi_rpc_command_embeds_in_memory_jpeg_image() {
        let cfg = ProviderConfig {
            active: ProviderKind::Pi,
            model: Some("openai/gpt-4o-mini".into()),
            ..Default::default()
        };
        let (cmd, payload) = build_pi_rpc_command(
            &cfg,
            Path::new("/bin/echo"),
            "describe this",
            zeroize::Zeroizing::new("aGVsbG8=".into()),
        )
        .unwrap();
        let args = args_of(&cmd);
        assert!(args.windows(2).any(|w| w == ["--mode", "rpc"]));
        assert!(args.contains(&"--no-session".to_owned()));
        assert!(
            args.windows(2)
                .any(|w| w == ["--model", "openai/gpt-4o-mini"])
        );
        assert!(payload.ends_with('\n'));
        let val: Value = serde_json::from_str(payload.trim_end()).unwrap();
        assert_eq!(val["type"], "prompt");
        assert_eq!(val["message"], "describe this");
        assert_eq!(val["images"][0]["type"], "image");
        assert_eq!(val["images"][0]["data"], "aGVsbG8=");
        assert_eq!(val["images"][0]["mimeType"], "image/jpeg");
    }

    #[test]
    fn pi_system_prompt_strips_frontmatter_and_header() {
        let prompt = pi_system_prompt();
        assert!(!prompt.starts_with("---"));
        assert!(!prompt.starts_with("# System prompt"));
        assert!(prompt.starts_with("You are a general-purpose assistant"));
    }
}
