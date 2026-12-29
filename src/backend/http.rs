// Streaming HTTP SSE client via `curl -K -` (no keys in argv, no new crates).
use super::{ChatRole, ChatTurn, EventTx, TURN_TIMEOUT, resolve_api_key};
use crate::{
    agy::Event,
    config::{ProviderConfig, ProviderKind, is_loopback_endpoint, validate_endpoint_url},
};
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_setfl},
};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 1024 * 1024;
const MAX_STDERR_BYTES: usize = 4096;
const MAX_ERROR_BODY_BYTES: usize = 8192;
const MAX_META_BYTES: usize = 256 * 1024;
const STATUS_MARKER: &str = "__DROPPY_HTTP_STATUS__:";

/// Quote a value safely for `curl -K -` config syntax.
/// Rejects NUL, CR, and LF so config directives and headers cannot be injected.
pub fn curl_quote(val: &str) -> Result<String> {
    if val.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n')) {
        bail!("Invalid control character in curl configuration value");
    }
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for ch in val.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(out)
}

/// Join a validated base endpoint with an API suffix without doubling `/v1`.
pub(crate) fn join_endpoint(base: &str, suffix: &str) -> String {
    let mut b = base.trim().trim_end_matches('/');
    if (suffix.starts_with("/v1/") || suffix == "/api/tags")
        && let Some(stripped) = b.strip_suffix("/v1")
    {
        b = stripped.trim_end_matches('/');
    }
    format!("{b}{suffix}")
}

fn proto_for_endpoint(endpoint: &str) -> &'static str {
    if endpoint.starts_with("http://") && is_loopback_endpoint(endpoint) {
        "=http"
    } else {
        "=https"
    }
}

fn build_curl_command(
    endpoint: &str,
    connect_timeout: u32,
    max_time: u32,
    streaming: bool,
) -> Command {
    let proto = proto_for_endpoint(endpoint);
    let mut cmd = Command::new("curl");
    crate::agy::filter_env(&mut cmd);
    cmd.args(["-K", "-", "-sS"]);
    if streaming {
        cmd.args(["-N", "--no-buffer"]);
    }
    cmd.args([
        "--connect-timeout",
        &connect_timeout.to_string(),
        "--max-time",
        &max_time.to_string(),
        "--proto",
        proto,
        "--proto-redir",
        proto,
        "--max-redirs",
        "0",
        "-w",
    ])
    .arg(format!("\n{STATUS_MARKER}%{{http_code}}\n"));
    cmd
}

fn write_config_stdin(
    child: &mut Child,
    config: &str,
    cancel: Option<&AtomicBool>,
    deadline: Instant,
) -> Result<()> {
    let mut stdin = child.stdin.take().context("Missing curl stdin")?;
    fcntl_setfl(&stdin, OFlags::NONBLOCK)?;
    let bytes = config.as_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            bail!("Request cancelled");
        }
        if Instant::now() >= deadline {
            bail!("Timed out sending request to curl");
        }
        match stdin.write(&bytes[offset..]) {
            Ok(0) => bail!("curl closed stdin unexpectedly"),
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

fn split_status_footer(body: &str) -> (&str, Option<u16>) {
    if let Some(idx) = body.rfind(STATUS_MARKER) {
        let code_str = body[idx + STATUS_MARKER.len()..].trim();
        let code = code_str.parse::<u16>().ok();
        return (body[..idx].trim_end_matches('\n'), code);
    }
    (body, None)
}

fn extract_error_message(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = val.pointer("/error/message").and_then(Value::as_str) {
            return Some(sanitize_error_text(msg));
        }
        if let Some(msg) = val.get("error").and_then(Value::as_str) {
            return Some(sanitize_error_text(msg));
        }
        if let Some(msg) = val.get("message").and_then(Value::as_str) {
            return Some(sanitize_error_text(msg));
        }
    }
    None
}

fn sanitize_error_text(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(240)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn run_curl_get(
    url: &str,
    headers: &[Zeroizing<String>],
    timeout_secs: u32,
    limit: usize,
) -> Result<(u16, String)> {
    let validated = validate_endpoint_url(url).map_err(|e| anyhow::anyhow!(e))?;
    let mut cfg = Zeroizing::new(String::new());
    cfg.push_str(&format!("url = {}\n", curl_quote(&validated)?));
    for h in headers {
        cfg.push_str(&format!("header = {}\n", curl_quote(h)?));
    }

    let mut cmd = build_curl_command(&validated, timeout_secs, timeout_secs, false);
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("Failed to launch curl")?;
    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_secs) + 1);
    if let Err(e) = write_config_stdin(&mut child, &cfg, None, deadline) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    drop(cfg);

    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing curl stdout");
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

    let mut out = Vec::new();
    let mut err_buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, true);
        let now = Instant::now();
        if now >= deadline {
            crate::agy::terminate_group(child, true);
            bail!("HTTP request timed out");
        }
        let rem = deadline.saturating_duration_since(now);
        let ts = Timespec::try_from(rem.min(Duration::from_millis(50))).ok();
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
                    crate::agy::drain_pipe(&mut stderr, &mut err_buf, MAX_STDERR_BYTES, true);
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(s)) => break s,
                            Ok(None) if Instant::now() < deadline => {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            _ => {
                                crate::agy::terminate_group(child, true);
                                bail!("curl timed out waiting to exit");
                            }
                        }
                    };
                    let text = String::from_utf8_lossy(&out);
                    let (body, code) = split_status_footer(&text);
                    if !status.success() {
                        let msg = sanitize_error_text(&String::from_utf8_lossy(&err_buf));
                        bail!(
                            "{}",
                            if msg.is_empty() {
                                format!("curl failed ({status})")
                            } else {
                                msg
                            }
                        );
                    }
                    return Ok((code.unwrap_or(0), body.to_owned()));
                }
                Ok(n) => {
                    if out.len().saturating_add(n) > limit {
                        crate::agy::terminate_group(child, true);
                        bail!("HTTP response exceeded size limit");
                    }
                    out.extend_from_slice(&chunk[..n]);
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

fn build_openai_body(
    model: &str,
    history: &[ChatTurn],
    prompt: &str,
    image_b64: Option<&str>,
) -> Result<Zeroizing<String>> {
    let mut messages = Vec::with_capacity(history.len() + 1);
    for turn in history {
        let role = match turn.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": turn.text }));
    }
    let user_content = if let Some(img) = image_b64 {
        json!([
            { "type": "text", "text": prompt },
            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{img}") } }
        ])
    } else {
        json!(prompt)
    };
    messages.push(json!({ "role": "user", "content": user_content }));
    let mut body = json!({
        "stream": true,
        "messages": messages,
    });
    if !model.is_empty() {
        body["model"] = json!(model);
    }
    Ok(Zeroizing::new(serde_json::to_string(&body)?))
}

fn build_anthropic_body(
    model: &str,
    history: &[ChatTurn],
    prompt: &str,
    image_b64: Option<&str>,
) -> Result<Zeroizing<String>> {
    let mut messages = Vec::with_capacity(history.len() + 1);
    for turn in history {
        let role = match turn.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": turn.text }));
    }
    let user_content = if let Some(img) = image_b64 {
        json!([
            {
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/jpeg",
                    "data": img
                }
            },
            { "type": "text", "text": prompt }
        ])
    } else {
        json!(prompt)
    };
    messages.push(json!({ "role": "user", "content": user_content }));
    let mut body = json!({
        "max_tokens": 4096,
        "stream": true,
        "messages": messages,
    });
    if !model.is_empty() {
        body["model"] = json!(model);
    }
    Ok(Zeroizing::new(serde_json::to_string(&body)?))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SseOutcome {
    Ignore,
    Delta(String),
    Done,
    Error(String),
}

pub(crate) fn parse_openai_sse_data(data: &str) -> SseOutcome {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return SseOutcome::Ignore;
    }
    if trimmed == "[DONE]" {
        return SseOutcome::Done;
    }
    let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed) else {
        return SseOutcome::Error("Malformed provider event".into());
    };
    if let Some(msg) = val.pointer("/error/message").and_then(Value::as_str) {
        return SseOutcome::Error(sanitize_error_text(msg));
    }
    if let Some(msg) = val.get("error").and_then(Value::as_str) {
        return SseOutcome::Error(sanitize_error_text(msg));
    }
    if let Some(text) = val
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        && !text.is_empty()
    {
        return SseOutcome::Delta(text.to_owned());
    }
    SseOutcome::Ignore
}

pub(crate) fn parse_anthropic_sse_data(event_name: &str, data: &str) -> SseOutcome {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return SseOutcome::Ignore;
    }
    let Ok(val @ Value::Object(_)) = serde_json::from_str::<Value>(trimmed) else {
        return SseOutcome::Error("Malformed provider event".into());
    };
    let kind = if !event_name.is_empty() {
        event_name
    } else {
        val.get("type").and_then(Value::as_str).unwrap_or("")
    };
    match kind {
        "content_block_delta" => {
            if let Some(text) = val.pointer("/delta/text").and_then(Value::as_str)
                && !text.is_empty()
            {
                return SseOutcome::Delta(text.to_owned());
            }
            SseOutcome::Ignore
        }
        "message_stop" => SseOutcome::Done,
        "error" => {
            let msg = val
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| val.get("message").and_then(Value::as_str))
                .unwrap_or("Anthropic stream error");
            SseOutcome::Error(sanitize_error_text(msg))
        }
        _ => SseOutcome::Ignore,
    }
}

#[derive(Default)]
struct SseEvent {
    name: String,
    data: String,
}
impl SseEvent {
    fn push(&mut self, field: &str) -> SseOutcome {
        if self.data.len().saturating_add(field.len()) >= MAX_SSE_LINE_BYTES {
            return SseOutcome::Error("Oversized SSE event".into());
        }
        self.data.push_str(field);
        self.data.push('\n');
        SseOutcome::Ignore
    }
    fn dispatch(&mut self, anthropic: bool) -> SseOutcome {
        let outcome = if anthropic {
            parse_anthropic_sse_data(&self.name, &self.data)
        } else {
            parse_openai_sse_data(&self.data)
        };
        self.name.clear();
        self.data.clear();
        outcome
    }
}

struct SseState {
    is_anthropic: bool,
    event: SseEvent,
    non_sse_buf: String,
    http_code: Option<u16>,
    emitted_bytes: usize,
    saw_done: bool,
    saw_error: bool,
}

impl SseState {
    fn new(is_anthropic: bool) -> Self {
        Self {
            is_anthropic,
            event: SseEvent::default(),
            non_sse_buf: String::new(),
            http_code: None,
            emitted_bytes: 0,
            saw_done: false,
            saw_error: false,
        }
    }

    fn apply_outcome(&mut self, outcome: SseOutcome, emit: &mut impl FnMut(Event) -> bool) -> bool {
        match outcome {
            SseOutcome::Ignore => true,
            SseOutcome::Delta(text) => {
                self.emitted_bytes = self.emitted_bytes.saturating_add(text.len());
                if self.emitted_bytes > MAX_REPLY_BYTES {
                    self.saw_error = true;
                    emit(Event::Failed("Provider reply exceeded 1 MiB limit".into()));
                    return false;
                }
                emit(Event::Delta(text))
            }
            SseOutcome::Done => {
                self.saw_done = true;
                true
            }
            SseOutcome::Error(msg) => {
                self.saw_error = true;
                emit(Event::Failed(msg));
                false
            }
        }
    }

    fn flush_pending(&mut self, emit: &mut impl FnMut(Event) -> bool) -> bool {
        if self.event.data.is_empty() {
            return true;
        }
        let outcome = self.event.dispatch(self.is_anthropic);
        self.apply_outcome(outcome, emit)
    }

    fn feed_line(&mut self, raw_line: &str, emit: &mut impl FnMut(Event) -> bool) -> bool {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = line.strip_prefix(STATUS_MARKER) {
            if !self.flush_pending(emit) {
                return false;
            }
            self.http_code = rest.trim().parse::<u16>().ok();
            return true;
        }
        if line == "event" || line.starts_with("event:") {
            self.event.name = line.strip_prefix("event:").unwrap_or("").trim().to_owned();
            return true;
        }
        if line.is_empty() || line == "data" || line.starts_with("data:") {
            let outcome = if line.is_empty() {
                self.event.dispatch(self.is_anthropic)
            } else {
                let field = line.strip_prefix("data:").unwrap_or("");
                self.event.push(field.strip_prefix(' ').unwrap_or(field))
            };
            self.apply_outcome(outcome, emit)
        } else {
            if !line.starts_with(':')
                && !line.starts_with("id:")
                && !line.starts_with("retry:")
                && self.non_sse_buf.len() < MAX_ERROR_BODY_BYTES
            {
                let avail = MAX_ERROR_BODY_BYTES - self.non_sse_buf.len();
                let take = super::floor_char_boundary(line, avail);
                self.non_sse_buf.push_str(&line[..take]);
                self.non_sse_buf.push('\n');
            }
            true
        }
    }

    fn finalize_event(&self, curl_status_ok: bool, stderr: &str) -> Option<Event> {
        if self.saw_error {
            return None;
        }
        if let Some(code) = self.http_code
            && !(200..300).contains(&code)
        {
            let detail =
                extract_error_message(&self.non_sse_buf).unwrap_or_else(|| format!("HTTP {code}"));
            return Some(Event::Failed(format!("HTTP {code}: {detail}")));
        }
        if !curl_status_ok {
            let err = sanitize_error_text(stderr);
            return Some(Event::Failed(if err.is_empty() {
                "HTTP request failed".into()
            } else {
                err
            }));
        }
        if self.saw_done
            && self
                .http_code
                .is_some_and(|code| (200..300).contains(&code))
        {
            Some(Event::Done)
        } else if let Some(msg) = extract_error_message(&self.non_sse_buf) {
            Some(Event::Failed(msg))
        } else {
            Some(Event::Failed(
                "Provider stream ended without confirmed completion".into(),
            ))
        }
    }
}

pub(crate) fn stream_turn(
    provider: &ProviderConfig,
    history: &[ChatTurn],
    prompt: &str,
    image_b64: Option<Zeroizing<String>>,
    cancel: &AtomicBool,
    tx: &EventTx,
) -> Result<()> {
    let raw_endpoint = provider
        .effective_endpoint()
        .context("Missing provider endpoint")?;
    let base = validate_endpoint_url(&raw_endpoint).map_err(|e| anyhow::anyhow!(e))?;
    let model = provider
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    if !model.is_empty() {
        crate::config::validate_provider_model(model).map_err(|e| anyhow::anyhow!(e))?;
    }

    let api_key = super::resolve_key_cancellable(provider, cancel)?;
    if !provider.is_local() && api_key.is_none() && provider.active != ProviderKind::Ollama {
        bail!(
            "Missing API key for {} (set it in Settings or enable env fallback)",
            provider.active.label()
        );
    }

    let is_anthropic = provider.active == ProviderKind::Anthropic;
    let url = if is_anthropic {
        join_endpoint(&base, "/v1/messages")
    } else {
        join_endpoint(&base, "/v1/chat/completions")
    };
    let img_ref = image_b64.as_deref().map(String::as_str);
    let body = if is_anthropic {
        build_anthropic_body(model, history, prompt, img_ref)?
    } else {
        build_openai_body(model, history, prompt, img_ref)?
    };
    drop(image_b64);

    let mut cfg = Zeroizing::new(String::new());
    cfg.push_str(&format!("url = {}\n", curl_quote(&url)?));
    cfg.push_str("header = \"content-type: application/json\"\n");
    if is_anthropic {
        cfg.push_str("header = \"anthropic-version: 2023-06-01\"\n");
        if let Some(ref key) = api_key {
            let hdr = Zeroizing::new(format!("x-api-key: {}", key.as_str()));
            let quoted = Zeroizing::new(curl_quote(&hdr)?);
            cfg.push_str("header = ");
            cfg.push_str(&quoted);
            cfg.push('\n');
        }
    } else if let Some(ref key) = api_key {
        let hdr = Zeroizing::new(format!("Authorization: Bearer {}", key.as_str()));
        let quoted = Zeroizing::new(curl_quote(&hdr)?);
        cfg.push_str("header = ");
        cfg.push_str(&quoted);
        cfg.push('\n');
    }
    drop(api_key);
    let quoted_body = Zeroizing::new(curl_quote(&body)?);
    cfg.push_str("data-raw = ");
    cfg.push_str(&quoted_body);
    cfg.push('\n');
    drop(quoted_body);
    drop(body);

    let mut cmd = build_curl_command(&base, 10, TURN_TIMEOUT.as_secs() as u32, true);
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if cancel.load(Ordering::Acquire) {
        bail!("Request cancelled");
    }
    let mut child = cmd.spawn().context("Failed to launch curl")?;
    let deadline = Instant::now() + TURN_TIMEOUT;
    if let Err(e) = write_config_stdin(&mut child, &cfg, Some(cancel), deadline) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    drop(cfg);

    let mut stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            crate::agy::terminate_group(child, true);
            bail!("Missing curl stdout");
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
    let mut sse = SseState::new(is_anthropic);
    let mut chunk = [0u8; 8192];

    let mut handle_line =
        |raw_line: &str| -> bool { sse.feed_line(raw_line, &mut |ev| tx.send(ev)) };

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
            bail!("HTTP stream timed out");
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
                        if !handle_line(&tail) {
                            crate::agy::terminate_group(child, true);
                            return Ok(());
                        }
                    }
                    if !sse.flush_pending(&mut |ev| tx.send(ev)) {
                        crate::agy::terminate_group(child, true);
                        return Ok(());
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
                                bail!("curl timed out waiting to exit");
                            }
                        }
                    };
                    if cancel.load(Ordering::Relaxed) {
                        tx.send(Event::Cancelled);
                        return Ok(());
                    }
                    if let Some(ev) =
                        sse.finalize_event(status.success(), &String::from_utf8_lossy(&err_buf))
                    {
                        tx.send(ev);
                    }
                    return Ok(());
                }
                Ok(n) => {
                    for part in chunk[..n].split_inclusive(|b| *b == b'\n') {
                        if line_buf.len().saturating_add(part.len()) > MAX_SSE_LINE_BYTES {
                            crate::agy::terminate_group(child, true);
                            bail!("Oversized SSE line");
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

fn parse_ollama_models(body: &str) -> Result<Vec<String>> {
    let val: Value = serde_json::from_str(body).context("Invalid JSON from Ollama")?;
    let arr = val
        .get("models")
        .and_then(Value::as_array)
        .context("Expected an Ollama models array")?;
    let mut models = Vec::with_capacity(arr.len());
    for entry in arr {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .context("Expected a model name for each Ollama entry")?;
        models.push(name.to_owned());
    }
    models.sort();
    models.dedup();
    Ok(models)
}

pub fn list_ollama_models(endpoint: Option<&str>) -> Result<Vec<String>> {
    let raw = endpoint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:11434");
    let base = validate_endpoint_url(raw).map_err(|e| anyhow::anyhow!(e))?;
    let url = join_endpoint(&base, "/api/tags");
    let (code, body) = run_curl_get(&url, &[], 3, MAX_META_BYTES)?;
    if !(200..300).contains(&code) {
        let detail = extract_error_message(&body).unwrap_or_else(|| format!("HTTP {code}"));
        bail!("Ollama returned {detail}");
    }
    parse_ollama_models(&body)
}

fn model_count(body: &str) -> Result<usize> {
    let response: Value = serde_json::from_str(body).context("Invalid models JSON")?;
    let models = response
        .get("data")
        .and_then(Value::as_array)
        .context("Expected a models data array")?;
    if models.iter().any(|m| {
        m.get("id")
            .and_then(Value::as_str)
            .is_none_or(|id| id.trim().is_empty())
    }) {
        bail!("Expected a model ID for each entry");
    }
    Ok(models.len())
}

pub fn test_connection(provider: &ProviderConfig) -> Result<String> {
    provider.valid().map_err(|e| anyhow::anyhow!(e))?;
    match provider.active {
        ProviderKind::Ollama => {
            let models = list_ollama_models(provider.endpoint.as_deref())?;
            let count = models.len();
            if let Some(m) = provider
                .model
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if models.iter().any(|x| x == m) {
                    Ok(format!(
                        "Model list received — {count} models ({m} available)"
                    ))
                } else {
                    Ok(format!(
                        "Model list received — {count} models ({m} not pulled)"
                    ))
                }
            } else {
                Ok(format!("Model list received — {count} models"))
            }
        }
        ProviderKind::OpenAiCompat | ProviderKind::Anthropic => {
            let ep = provider.effective_endpoint().context("Missing endpoint")?;
            let base = validate_endpoint_url(&ep).map_err(|e| anyhow::anyhow!(e))?;
            let key = resolve_api_key(provider)?;
            if !provider.is_local() && key.is_none() {
                bail!("Missing API key (save it in Settings or enable env fallback)");
            }
            let url = join_endpoint(&base, "/v1/models");
            let mut headers = Vec::new();
            if provider.active == ProviderKind::Anthropic {
                headers.push(Zeroizing::new("anthropic-version: 2023-06-01".to_owned()));
                if let Some(ref k) = key {
                    headers.push(Zeroizing::new(format!("x-api-key: {}", k.as_str())));
                }
            } else if let Some(ref k) = key {
                headers.push(Zeroizing::new(format!(
                    "Authorization: Bearer {}",
                    k.as_str()
                )));
            }
            let (code, body) = run_curl_get(&url, &headers, 5, MAX_META_BYTES)?;
            if !(200..300).contains(&code) {
                let detail = extract_error_message(&body).unwrap_or_else(|| format!("HTTP {code}"));
                bail!("HTTP {code}: {detail}");
            }
            let count = model_count(&body)?;
            Ok(format!(
                "Model list received (HTTP {code}) — {count} models"
            ))
        }
        ProviderKind::Agy
        | ProviderKind::OpenCode
        | ProviderKind::Codex
        | ProviderKind::Claude
        | ProviderKind::Pi => {
            let bin = provider
                .active
                .binary_name()
                .context("Missing binary name")?;
            let path = super::cli::find_binary(bin)
                .with_context(|| format!("{} binary ({bin}) not found", provider.active.label()))?;
            let mut cmd = Command::new(path);
            crate::agy::filter_env(&mut cmd);
            cmd.arg("--version");
            let out = crate::agy::run_stdout_bounded(cmd, 4096, Duration::from_secs(3))?;
            let first_line = String::from_utf8_lossy(&out)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            if first_line.is_empty() {
                Ok(format!("{} installed", provider.active.label()))
            } else {
                Ok(format!(
                    "{} installed ({first_line})",
                    provider.active.label()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_quote_escapes_and_rejects_control_chars() {
        assert_eq!(curl_quote("hello").unwrap(), r#""hello""#);
        assert_eq!(curl_quote(r#"a"b\c"#).unwrap(), r#""a\"b\\c""#);
        assert!(curl_quote("line1\nheader = evil").is_err());
        assert!(curl_quote("line1\rline2").is_err());
        assert!(curl_quote("abc\0def").is_err());
    }

    #[test]
    fn join_endpoint_avoids_double_v1() {
        assert_eq!(
            join_endpoint("https://api.openai.com", "/v1/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            join_endpoint("https://api.openai.com/v1", "/v1/chat/completions"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            join_endpoint("https://api.openai.com/v1/", "/v1/messages"),
            "https://api.openai.com/v1/messages"
        );
        assert_eq!(
            join_endpoint("http://127.0.0.1:11434/v1/", "/api/tags"),
            "http://127.0.0.1:11434/api/tags"
        );
        assert_eq!(
            join_endpoint("http://127.0.0.1:11434", "/api/tags"),
            "http://127.0.0.1:11434/api/tags"
        );
    }

    #[test]
    fn proto_locks_remote_to_https() {
        assert_eq!(proto_for_endpoint("http://127.0.0.1:11434"), "=http");
        assert_eq!(proto_for_endpoint("http://localhost:11434"), "=http");
        assert_eq!(proto_for_endpoint("https://127.0.0.1:8443"), "=https");
        assert_eq!(proto_for_endpoint("https://api.openai.com"), "=https");
    }

    #[test]
    fn openai_sse_parser_handles_delta_done_error_and_malformed() {
        assert_eq!(
            parse_openai_sse_data(r#" {"choices":[{"delta":{"content":"Hello"}}]}"#),
            SseOutcome::Delta("Hello".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#),
            SseOutcome::Ignore
        );
        assert_eq!(parse_openai_sse_data(" [DONE] "), SseOutcome::Done);
        assert_eq!(
            parse_openai_sse_data("{not json"),
            SseOutcome::Error("Malformed provider event".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"error":{"message":"Invalid API key"}}"#),
            SseOutcome::Error("Invalid API key".into())
        );
    }

    #[test]
    fn anthropic_sse_parser_handles_events() {
        assert_eq!(
            parse_anthropic_sse_data(
                "content_block_delta",
                r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi!"}}"#
            ),
            SseOutcome::Delta("Hi!".into())
        );
        assert_eq!(
            parse_anthropic_sse_data("message_stop", r#"{"type":"message_stop"}"#),
            SseOutcome::Done
        );
        assert_eq!(
            parse_anthropic_sse_data(
                "error",
                r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#
            ),
            SseOutcome::Error("Overloaded".into())
        );
        assert_eq!(
            parse_anthropic_sse_data("ping", r#"{"type":"ping"}"#),
            SseOutcome::Ignore
        );
    }

    #[test]
    fn sse_state_handles_multiline_eof_and_completion_gates() {
        // Multi-line data joined with blank line + STATUS_MARKER.
        let mut s = SseState::new(false);
        let mut events = Vec::new();
        assert!(s.feed_line("data: {\"choices\":[", &mut |e| {
            events.push(e);
            true
        }));
        assert!(
            s.feed_line("data: {\"delta\":{\"content\":\"hi\"}}]}", &mut |e| {
                events.push(e);
                true
            })
        );
        assert!(s.feed_line("", &mut |e| {
            events.push(e);
            true
        }));
        // Final [DONE] without trailing blank line before STATUS_MARKER.
        assert!(s.feed_line("data: [DONE]", &mut |e| {
            events.push(e);
            true
        }));
        assert!(s.feed_line(&format!("{STATUS_MARKER}200"), &mut |e| {
            events.push(e);
            true
        }));
        assert_eq!(events, vec![Event::Delta("hi".into())]);
        assert_eq!(s.finalize_event(true, ""), Some(Event::Done));

        // Curl non-zero exit after saw_done must fail.
        assert!(matches!(
            s.finalize_event(false, "transfer closed"),
            Some(Event::Failed(msg)) if msg.contains("transfer closed")
        ));

        // Clean HTTP 200 EOF without completion marker fails.
        let mut incomplete = SseState::new(false);
        let mut events = Vec::new();
        assert!(incomplete.feed_line(
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}",
            &mut |e| {
                events.push(e);
                true
            }
        ));
        assert!(
            incomplete.feed_line(&format!("{STATUS_MARKER}200"), &mut |e| {
                events.push(e);
                true
            })
        );
        assert!(matches!(
            incomplete.finalize_event(true, ""),
            Some(Event::Failed(msg)) if msg.contains("without confirmed completion")
        ));

        // Anthropic event name resets on blank line and bare event; final event flushes on EOF.
        let mut anth = SseState::new(true);
        let mut events = Vec::new();
        assert!(anth.feed_line("event: content_block_delta", &mut |e| {
            events.push(e);
            true
        }));
        assert!(
            anth.feed_line("data: {\"delta\":{\"text\":\"ok\"}}", &mut |e| {
                events.push(e);
                true
            })
        );
        assert!(anth.feed_line("", &mut |e| {
            events.push(e);
            true
        }));
        assert!(anth.feed_line("event: message_stop", &mut |e| {
            events.push(e);
            true
        }));
        assert!(anth.feed_line("data: {}", &mut |e| {
            events.push(e);
            true
        }));
        assert!(anth.flush_pending(&mut |e| {
            events.push(e);
            true
        }));
        assert!(anth.feed_line(&format!("{STATUS_MARKER}200"), &mut |e| {
            events.push(e);
            true
        }));
        assert_eq!(events, vec![Event::Delta("ok".into())]);
        assert_eq!(anth.finalize_event(true, ""), Some(Event::Done));

        // Malformed JSON stops stream immediately.
        let mut bad = SseState::new(false);
        let mut events = Vec::new();
        assert!(bad.feed_line("data: {broken", &mut |e| {
            events.push(e);
            true
        }));
        assert!(!bad.feed_line("", &mut |e| {
            events.push(e);
            true
        }));
        assert!(bad.saw_error);
        assert_eq!(
            events,
            vec![Event::Failed("Malformed provider event".into())]
        );
        assert_eq!(bad.finalize_event(true, ""), None);

        // Non-JSON 200 HTML response fails.
        let mut html = SseState::new(false);
        assert!(html.feed_line("<html><body>Welcome</body></html>", &mut |_| true));
        assert!(html.feed_line(&format!("{STATUS_MARKER}200"), &mut |_| true));
        assert!(matches!(
            html.finalize_event(true, ""),
            Some(Event::Failed(_))
        ));
    }

    #[test]
    fn model_list_validators_reject_invalid_payloads() {
        assert_eq!(
            parse_ollama_models(r#"{"models":[{"name":"b"},{"name":"a"},{"name":"a"}]}"#).unwrap(),
            vec!["a", "b"]
        );
        assert!(parse_ollama_models("<html>welcome</html>").is_err());
        assert!(parse_ollama_models(r#"{"models":[{}]}"#).is_err());
        assert!(parse_ollama_models(r#"{"models":[{"name":""}]}"#).is_err());
        assert_eq!(model_count(r#"{"data":[{"id":"gpt-test"}]}"#).unwrap(), 1);
        assert!(model_count("<html>welcome</html>").is_err());
        assert!(model_count(r#"{"data":[{"id":" "}]}"#).is_err());
    }
}
