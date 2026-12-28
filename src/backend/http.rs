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
const STATUS_MARKER: &str = "__DROPY_HTTP_STATUS__:";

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
                    if !status.success() && code.unwrap_or(0) == 0 {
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
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return SseOutcome::Ignore;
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
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return SseOutcome::Ignore;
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

    let api_key = resolve_api_key(provider)?;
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
    let mut non_sse_buf = String::new();
    let mut current_event = String::new();
    let mut http_code: Option<u16> = None;
    let mut emitted_bytes = 0usize;
    let mut saw_done = false;
    let mut saw_error = false;
    let mut chunk = [0u8; 8192];

    let mut handle_line = |raw_line: &str| -> bool {
        let line = raw_line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix(STATUS_MARKER) {
            http_code = rest.trim().parse::<u16>().ok();
            return true;
        }
        if line.is_empty() {
            current_event.clear();
            return true;
        }
        if line.starts_with(':') || line.starts_with("id:") || line.starts_with("retry:") {
            return true;
        }
        if let Some(ev) = line.strip_prefix("event:") {
            current_event = ev.trim().to_owned();
            return true;
        }
        if let Some(data) = line.strip_prefix("data:") {
            let outcome = if is_anthropic {
                parse_anthropic_sse_data(&current_event, data)
            } else {
                parse_openai_sse_data(data)
            };
            match outcome {
                SseOutcome::Ignore => true,
                SseOutcome::Delta(text) => {
                    emitted_bytes = emitted_bytes.saturating_add(text.len());
                    if emitted_bytes > MAX_REPLY_BYTES {
                        saw_error = true;
                        tx.send(Event::Failed("Provider reply exceeded 1 MiB limit".into()));
                        return false;
                    }
                    tx.send(Event::Delta(text))
                }
                SseOutcome::Done => {
                    saw_done = true;
                    true
                }
                SseOutcome::Error(msg) => {
                    saw_error = true;
                    tx.send(Event::Failed(msg));
                    false
                }
            }
        } else {
            if non_sse_buf.len() < MAX_ERROR_BODY_BYTES {
                let avail = MAX_ERROR_BODY_BYTES - non_sse_buf.len();
                let take = super::floor_char_boundary(line, avail);
                non_sse_buf.push_str(&line[..take]);
                non_sse_buf.push('\n');
            }
            true
        }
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
                                bail!("curl timed out waiting to exit");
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
                    if let Some(code) = http_code
                        && !(200..300).contains(&code)
                    {
                        let detail = extract_error_message(&non_sse_buf)
                            .unwrap_or_else(|| format!("HTTP {code}"));
                        tx.send(Event::Failed(format!("HTTP {code}: {detail}")));
                        return Ok(());
                    }
                    if !status.success() && !saw_done {
                        let err = sanitize_error_text(&String::from_utf8_lossy(&err_buf));
                        tx.send(Event::Failed(if err.is_empty() {
                            format!("HTTP request failed ({status})")
                        } else {
                            err
                        }));
                        return Ok(());
                    }
                    if saw_done || emitted_bytes > 0 {
                        tx.send(Event::Done);
                    } else if let Some(msg) = extract_error_message(&non_sse_buf) {
                        tx.send(Event::Failed(msg));
                    } else {
                        tx.send(Event::Failed("Provider returned an empty response".into()));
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
    let val: Value = serde_json::from_str(&body).context("Invalid JSON from Ollama")?;
    let mut models: Vec<String> = val
        .get("models")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    models.sort();
    models.dedup();
    Ok(models)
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
                    Ok(format!("Connected — {count} models ({m} available)"))
                } else {
                    Ok(format!("Connected — {count} models ({m} not pulled)"))
                }
            } else {
                Ok(format!("Connected — {count} models"))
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
            let count = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("data").and_then(Value::as_array).map(Vec::len));
            match count {
                Some(n) => Ok(format!("Connected (HTTP {code}) — {n} models")),
                None => Ok(format!("Connected (HTTP {code})")),
            }
        }
        ProviderKind::Agy | ProviderKind::OpenCode | ProviderKind::Codex | ProviderKind::Claude => {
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
                Ok(format!("{} ready", provider.active.label()))
            } else {
                Ok(format!("{} ready ({first_line})", provider.active.label()))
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
        assert_eq!(parse_openai_sse_data("{not json"), SseOutcome::Ignore);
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
}
