// Streaming HTTP SSE client via `curl -K -` (no keys in argv, no new crates).
use super::{ChatRole, ChatTurn, EventTx, REPLY_STYLE, TURN_TIMEOUT, resolve_api_key};
use crate::{
    agy::Event,
    config::{ProviderConfig, ProviderKind, is_loopback_endpoint, validate_endpoint_url},
};
use anyhow::{Context, Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};
use serde::Serialize;
use serde_json::Value;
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
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

fn set_nonblocking_fd<Fd: rustix::fd::AsFd>(fd: &Fd) -> Result<()> {
    let flags = fcntl_getfl(fd)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
    Ok(())
}

fn push_curl_quoted(out: &mut Zeroizing<String>, val: &str) -> Result<()> {
    if val.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n')) {
        bail!("Invalid control character in curl configuration value");
    }
    out.push('"');
    for ch in val.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
    Ok(())
}

fn make_status_marker() -> String {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut bytes).is_ok()
    {
        let mut hex = String::with_capacity(48);
        hex.push_str("__DROPPY_HTTP_");
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(hex, "{b:02x}");
        }
        hex.push_str("__:");
        return hex;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("__DROPPY_HTTP_{:x}_{}_{seq}__:", nanos, std::process::id())
}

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
    status_marker: &str,
) -> Command {
    let proto = proto_for_endpoint(endpoint);
    let mut cmd = Command::new("curl");
    crate::policy::filter_backend_env(&mut cmd);
    // `-q` must be the first argument to disable ~/.curlrc; loopback HTTP and HTTPS bypass proxies.
    cmd.args(crate::policy::curl_hardening_args(endpoint));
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
    .arg(format!("\n{status_marker}%{{http_code}}\n"));
    cmd
}

fn write_config_stdin(
    child: &mut Child,
    bytes: &[u8],
    cancel: Option<&AtomicBool>,
    deadline: Instant,
) -> Result<()> {
    let mut stdin = child.stdin.take().context("Missing curl stdin")?;
    fcntl_setfl(&stdin, OFlags::NONBLOCK)?;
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

fn split_status_footer<'a>(body: &'a str, status_marker: &str) -> (&'a str, Option<u16>) {
    if let Some(idx) = body.rfind(status_marker) {
        let code_str = body[idx + status_marker.len()..].trim();
        let code = code_str.parse::<u16>().ok();
        return (body[..idx].trim_end_matches('\n'), code);
    }
    (body, None)
}

fn extract_error_message_redacted(body: &str, secret: Option<&str>) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = val.pointer("/error/message").and_then(Value::as_str) {
            return Some(crate::policy::redact_and_sanitize_error(
                msg,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            ));
        }
        if let Some(msg) = val.get("error").and_then(Value::as_str) {
            return Some(crate::policy::redact_and_sanitize_error(
                msg,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            ));
        }
        if let Some(msg) = val.get("message").and_then(Value::as_str) {
            return Some(crate::policy::redact_and_sanitize_error(
                msg,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            ));
        }
    }
    None
}

fn extract_error_message(body: &str) -> Option<String> {
    extract_error_message_redacted(body, None)
}

fn run_curl_get(
    url: &str,
    headers: &[Zeroizing<String>],
    timeout_secs: u32,
    limit: usize,
    secret: Option<&str>,
) -> Result<(u16, String)> {
    let validated = validate_endpoint_url(url).map_err(|e| anyhow::anyhow!(e))?;
    let extra_cap = headers.iter().map(|h| h.len() + 16).sum::<usize>();
    let mut cfg = Zeroizing::new(String::with_capacity(validated.len() + 16 + extra_cap));
    cfg.push_str("url = ");
    push_curl_quoted(&mut cfg, &validated)?;
    cfg.push('\n');
    for h in headers {
        cfg.push_str("header = ");
        push_curl_quoted(&mut cfg, h)?;
        cfg.push('\n');
    }

    let status_marker = make_status_marker();
    let mut cmd = build_curl_command(
        &validated,
        timeout_secs,
        timeout_secs,
        false,
        &status_marker,
    );
    cmd.process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("Failed to launch curl")?;
    let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_secs) + 1);
    if let Err(e) = write_config_stdin(&mut child, cfg.as_bytes(), None, deadline) {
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
    if let Err(e) = set_nonblocking_fd(&stdout) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    if let Some(ref e) = stderr {
        let _ = set_nonblocking_fd(e);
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
                    let (body, code) = split_status_footer(&text, &status_marker);
                    if !status.success() {
                        let msg = crate::policy::redact_and_sanitize_error(
                            &String::from_utf8_lossy(&err_buf),
                            secret,
                            crate::policy::MAX_ERROR_CHARS,
                        );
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

// serde_json emits compact JSON with no literal NUL, CR or LF. Escape
// its quotes and backslashes directly into the final curl config. This avoids
// materializing image-sized JSON values, data URLs and intermediate strings.
struct CurlJson<'a>(&'a mut Vec<u8>);

impl Write for CurlJson<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let extra = bytes.iter().filter(|&&b| matches!(b, b'"' | b'\\')).count();
        let needed = self
            .0
            .len()
            .checked_add(bytes.len())
            .and_then(|n| n.checked_add(extra))
            .and_then(|n| n.checked_add(2))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "request size overflow"))?;
        if !crate::agy::grow_zeroized(self.0, needed, MAX_REQUEST_BYTES) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "request exceeds size limit",
            ));
        }
        if extra == 0 {
            self.0.extend_from_slice(bytes);
        } else {
            for &b in bytes {
                if matches!(b, b'"' | b'\\') {
                    self.0.push(b'\\');
                }
                self.0.push(b);
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    model: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<&'static str>,
    stream: bool,
    messages: Vec<Message<'a>>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: Content<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Content<'a> {
    Plain(&'a str),
    Blocks([Block<'a>; 2]),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: ImageUrl<'a> },
    Image { source: ImageSource<'a> },
}

#[derive(Serialize)]
struct ImageUrl<'a> {
    url: std::fmt::Arguments<'a>,
}

#[derive(Serialize)]
struct ImageSource<'a> {
    r#type: &'static str,
    media_type: &'static str,
    data: &'a str,
}

fn append_request(
    cfg: &mut Vec<u8>,
    anthropic: bool,
    model: &str,
    history: &[ChatTurn],
    prompt: &str,
    image: Option<&str>,
) -> Result<()> {
    let mut messages = Vec::with_capacity(history.len() + 2);
    if !anthropic {
        messages.push(Message {
            role: "system",
            content: Content::Plain(REPLY_STYLE),
        });
    }
    for turn in history {
        let role = match turn.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        messages.push(Message {
            role,
            content: Content::Plain(&turn.text),
        });
    }
    let text = Block::Text { text: prompt };
    let data = image.unwrap_or_default();
    let url = format_args!("data:image/jpeg;base64,{data}");
    let content = match image {
        None => Content::Plain(prompt),
        Some(data) if anthropic => {
            let source = ImageSource {
                r#type: "base64",
                media_type: "image/jpeg",
                data,
            };
            Content::Blocks([Block::Image { source }, text])
        }
        Some(_) => Content::Blocks([
            text,
            Block::ImageUrl {
                image_url: ImageUrl { url },
            },
        ]),
    };
    messages.push(Message {
        role: "user",
        content,
    });
    let request = Request {
        model,
        max_tokens: anthropic.then_some(4096),
        system: anthropic.then_some(REPLY_STYLE),
        stream: true,
        messages,
    };
    cfg.extend_from_slice(b"data-raw = \"");
    serde_json::to_writer(CurlJson(cfg), &request)?;
    cfg.extend_from_slice(b"\"\n");
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SseOutcome {
    Ignore,
    Delta(String),
    Done,
    Error(String),
}

pub(crate) fn parse_openai_sse_data_redacted(data: &str, secret: Option<&str>) -> SseOutcome {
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
    if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| err.as_str().filter(|s| !s.is_empty()))
            .or_else(|| {
                err.get("type")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                err.get("code")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Provider stream error");
        return SseOutcome::Error(crate::policy::redact_and_sanitize_error(
            msg,
            secret,
            crate::policy::MAX_ERROR_CHARS,
        ));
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

#[cfg(test)]
pub(crate) fn parse_openai_sse_data(data: &str) -> SseOutcome {
    parse_openai_sse_data_redacted(data, None)
}

pub(crate) fn parse_anthropic_sse_data_redacted(
    event_name: &str,
    data: &str,
    secret: Option<&str>,
) -> SseOutcome {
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
            SseOutcome::Error(crate::policy::redact_and_sanitize_error(
                msg,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            ))
        }
        _ => SseOutcome::Ignore,
    }
}

#[cfg(test)]
pub(crate) fn parse_anthropic_sse_data(event_name: &str, data: &str) -> SseOutcome {
    parse_anthropic_sse_data_redacted(event_name, data, None)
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
    fn dispatch(&mut self, anthropic: bool, secret: Option<&str>) -> SseOutcome {
        let outcome = if anthropic {
            parse_anthropic_sse_data_redacted(&self.name, &self.data, secret)
        } else {
            parse_openai_sse_data_redacted(&self.data, secret)
        };
        self.name.clear();
        self.data.clear();
        if self.data.capacity() > 64 * 1024 {
            self.data.shrink_to(4096);
        }
        outcome
    }
}

struct SseState {
    is_anthropic: bool,
    status_marker: String,
    secret: Option<Zeroizing<String>>,
    event: SseEvent,
    non_sse_buf: String,
    http_code: Option<u16>,
    emitted_bytes: usize,
    saw_done: bool,
    saw_error: bool,
}

impl SseState {
    #[cfg(test)]
    fn new(is_anthropic: bool, status_marker: String) -> Self {
        Self::new_redacted(is_anthropic, status_marker, None)
    }

    fn new_redacted(is_anthropic: bool, status_marker: String, secret: Option<&str>) -> Self {
        Self {
            is_anthropic,
            status_marker,
            secret: secret
                .filter(|s| !s.is_empty())
                .map(|s| Zeroizing::new(s.to_owned())),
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
        let secret = self.secret.as_deref().map(String::as_str);
        let outcome = self.event.dispatch(self.is_anthropic, secret);
        self.apply_outcome(outcome, emit)
    }

    fn feed_line(&mut self, raw_line: &str, emit: &mut impl FnMut(Event) -> bool) -> bool {
        let line = raw_line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = line.strip_prefix(self.status_marker.as_str()) {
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
                let secret = self.secret.as_deref().map(String::as_str);
                self.event.dispatch(self.is_anthropic, secret)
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

    fn finalize_event(
        &self,
        curl_status_ok: bool,
        stderr: &str,
        secret: Option<&str>,
    ) -> Option<Event> {
        if self.saw_error {
            return None;
        }
        if let Some(code) = self.http_code
            && !(200..300).contains(&code)
        {
            let detail = extract_error_message_redacted(&self.non_sse_buf, secret)
                .unwrap_or_else(|| format!("HTTP {code}"));
            return Some(Event::Failed(format!("HTTP {code}: {detail}")));
        }
        if !curl_status_ok {
            let err = crate::policy::redact_and_sanitize_error(
                stderr,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            );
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
        } else if let Some(msg) = extract_error_message_redacted(&self.non_sse_buf, secret) {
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
    let capacity = img_ref.map_or(0, str::len)
        + prompt.len()
        + history.iter().map(|t| t.text.len() + 64).sum::<usize>()
        + 4096;
    let mut cfg = Zeroizing::new(String::with_capacity(capacity));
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
    let mut cfg = Zeroizing::new(std::mem::take(&mut *cfg).into_bytes());
    append_request(&mut cfg, is_anthropic, model, history, prompt, img_ref)?;
    drop(image_b64);

    let status_marker = make_status_marker();
    let mut cmd = build_curl_command(
        &base,
        10,
        TURN_TIMEOUT.as_secs() as u32,
        true,
        &status_marker,
    );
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
    if let Err(e) = set_nonblocking_fd(&stdout) {
        crate::agy::terminate_group(child, true);
        return Err(e);
    }
    if let Some(ref e) = stderr {
        let _ = set_nonblocking_fd(e);
    }

    let mut line_buf = Vec::new();
    let mut err_buf = Vec::new();
    let secret = api_key.as_deref().map(String::as_str);
    let mut sse = SseState::new_redacted(is_anthropic, status_marker, secret);
    let mut chunk = [0u8; 8192];

    let mut emit_redacted = |ev: Event| -> bool {
        let ev = match ev {
            Event::Failed(msg) => Event::Failed(crate::policy::redact_and_sanitize_error(
                &msg,
                secret,
                crate::policy::MAX_ERROR_CHARS,
            )),
            other => other,
        };
        tx.send(ev)
    };
    let mut handle_line = |raw_line: &str| -> bool { sse.feed_line(raw_line, &mut emit_redacted) };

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
                    if !sse.flush_pending(&mut emit_redacted) {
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
                    if let Some(ev) = sse.finalize_event(
                        status.success(),
                        &String::from_utf8_lossy(&err_buf),
                        secret,
                    ) {
                        emit_redacted(ev);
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
    let (code, body) = run_curl_get(&url, &[], 3, MAX_META_BYTES, None)?;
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

fn format_http_status_error(code: u16, body: &str, secret: Option<&str>) -> String {
    match extract_error_message_redacted(body, secret) {
        Some(detail) => format!("HTTP {code}: {detail}"),
        None => format!("HTTP {code}"),
    }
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
            let (code, body) = run_curl_get(
                &url,
                &headers,
                5,
                MAX_META_BYTES,
                key.as_deref().map(String::as_str),
            )?;
            if !(200..300).contains(&code) {
                bail!(
                    "{}",
                    format_http_status_error(code, &body, key.as_deref().map(String::as_str))
                );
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
            if let Some(folder) = &provider.pi_project {
                super::cli::check_pi_project(folder)?;
            }
            if let Some(local) = &provider.pi_local {
                if !list_ollama_models(None)?.contains(&local.model) {
                    bail!("Model missing from local Ollama. Refresh models in Pi settings.");
                }
                return Ok(format!(
                    "Pi {first_line} · {} available in Ollama",
                    local.model
                ));
            }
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
    fn request_serialization_preserves_both_wire_formats_and_curl_quoting() {
        let history = [
            ChatTurn {
                role: ChatRole::User,
                text: "first".into(),
            },
            ChatTurn {
                role: ChatRole::Assistant,
                text: "reply".into(),
            },
        ];
        let prompt = "雪 \"quoted\" \\\nheader = evil\r\0";
        let large = "abcd".repeat(256 * 1024);
        for anthropic in [false, true] {
            for image in [None, Some(large.as_str())] {
                let model = if image.is_some() { "demo" } else { "" };
                let mut cfg = Vec::with_capacity(large.len() + 4096);
                let allocation = cfg.as_ptr();
                append_request(&mut cfg, anthropic, model, &history, prompt, image).unwrap();
                assert_eq!(allocation, cfg.as_ptr());
                let config = std::str::from_utf8(&cfg).unwrap();
                let quoted = config
                    .strip_prefix("data-raw = ")
                    .unwrap()
                    .strip_suffix('\n')
                    .unwrap();
                let json: String = serde_json::from_str(quoted).unwrap();
                assert_eq!(quoted, curl_quote(&json).unwrap());
                let body: Value = serde_json::from_str(&json).unwrap();
                assert_eq!(body["stream"], true);
                assert_eq!(
                    body.get("max_tokens").and_then(Value::as_u64),
                    anthropic.then_some(4096)
                );
                assert_eq!(
                    body.get("model").and_then(Value::as_str),
                    image.map(|_| "demo")
                );
                let messages = body["messages"].as_array().unwrap();
                let turns = if anthropic {
                    assert_eq!(body["system"], REPLY_STYLE);
                    &messages[..]
                } else {
                    assert!(body.get("system").is_none());
                    assert_eq!(messages[0]["role"], "system");
                    assert_eq!(messages[0]["content"], REPLY_STYLE);
                    &messages[1..]
                };
                assert_eq!(turns.len(), 3);
                assert_eq!(turns[0]["role"], "user");
                assert_eq!(turns[0]["content"], "first");
                assert_eq!(turns[1]["role"], "assistant");
                assert_eq!(turns[1]["content"], "reply");
                assert_eq!(turns[2]["role"], "user");
                let content = &turns[2]["content"];
                match image {
                    None => assert_eq!(content, prompt),
                    Some(data) if anthropic => {
                        assert_eq!(content[0]["type"], "image");
                        assert_eq!(content[0]["source"]["data"], data);
                        assert_eq!(content[0]["source"]["media_type"], "image/jpeg");
                        assert_eq!(content[0]["source"]["type"], "base64");
                        assert_eq!(content[1]["text"], prompt);
                    }
                    Some(data) => {
                        assert_eq!(content[0]["text"], prompt);
                        assert_eq!(content[1]["type"], "image_url");
                        assert_eq!(
                            content[1]["image_url"]["url"],
                            format!("data:image/jpeg;base64,{data}")
                        );
                    }
                }
            }
        }
    }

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

        let local_cmd = build_curl_command("http://127.0.0.1:11434", 5, 10, false, "__M__:");
        let local_args: Vec<_> = local_cmd.get_args().collect();
        assert_eq!(
            local_args.first().copied(),
            Some(std::ffi::OsStr::new("-q"))
        );
        assert!(local_args.contains(&std::ffi::OsStr::new("-g")));
        assert!(local_args.windows(2).any(|w| w == ["--noproxy", "*"]));

        let remote_cmd = build_curl_command("https://api.openai.com", 5, 10, false, "__M__:");
        let remote_args: Vec<_> = remote_cmd.get_args().collect();
        assert_eq!(
            remote_args.first().copied(),
            Some(std::ffi::OsStr::new("-q"))
        );
        assert!(remote_args.contains(&std::ffi::OsStr::new("-g")));
        assert!(!remote_args.windows(2).any(|w| w == ["--noproxy", "*"]));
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
        assert_eq!(
            parse_openai_sse_data_redacted(
                r#"{"error":{"type":"auth_sk-secret-123"}}"#,
                Some("sk-secret-123")
            ),
            SseOutcome::Error("auth_[redacted]".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"error":{"code":"rate_limit_exceeded"}}"#),
            SseOutcome::Error("rate_limit_exceeded".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"error":{}}"#),
            SseOutcome::Error("Provider stream error".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"error":"plain string error"}"#),
            SseOutcome::Error("plain string error".into())
        );
        assert_eq!(
            parse_openai_sse_data(r#"{"error":null,"choices":[{"delta":{"content":"ok"}}]}"#),
            SseOutcome::Delta("ok".into())
        );
    }

    #[test]
    fn http_status_error_does_not_duplicate_code_on_non_json_body() {
        assert_eq!(
            format_http_status_error(401, "<html>Unauthorized</html>", None),
            "HTTP 401"
        );
        assert_eq!(
            format_http_status_error(
                401,
                r#"{"error":{"message":"bad key sk-secret-123"}}"#,
                Some("sk-secret-123")
            ),
            "HTTP 401: bad key [redacted]"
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
        let marker = "__DROPPY_TEST_MARKER__:";
        // Multi-line data joined with blank line + marker.
        let mut s = SseState::new(false, marker.into());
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
        assert!(s.feed_line(&format!("{marker}200"), &mut |e| {
            events.push(e);
            true
        }));
        assert_eq!(events, vec![Event::Delta("hi".into())]);
        assert_eq!(s.finalize_event(true, "", None), Some(Event::Done));

        // Curl non-zero exit after saw_done must fail.
        assert!(matches!(
            s.finalize_event(false, "transfer closed", None),
            Some(Event::Failed(msg)) if msg.contains("transfer closed")
        ));

        // Clean HTTP 200 EOF without completion marker fails.
        let mut incomplete = SseState::new(false, marker.into());
        let mut events = Vec::new();
        assert!(incomplete.feed_line(
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}",
            &mut |e| {
                events.push(e);
                true
            }
        ));
        assert!(incomplete.feed_line(&format!("{marker}200"), &mut |e| {
            events.push(e);
            true
        }));
        assert!(matches!(
            incomplete.finalize_event(true, "", None),
            Some(Event::Failed(msg)) if msg.contains("without confirmed completion")
        ));

        // Anthropic event name resets on blank line and bare event; final event flushes on EOF.
        let mut anth = SseState::new(true, marker.into());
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
        assert!(anth.feed_line(&format!("{marker}200"), &mut |e| {
            events.push(e);
            true
        }));
        assert_eq!(events, vec![Event::Delta("ok".into())]);
        assert_eq!(anth.finalize_event(true, "", None), Some(Event::Done));

        // Malformed JSON stops stream immediately.
        let mut bad = SseState::new(false, marker.into());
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
        assert_eq!(bad.finalize_event(true, "", None), None);

        // Non-JSON 200 HTML response fails.
        let mut html = SseState::new(false, marker.into());
        assert!(html.feed_line("<html><body>Welcome</body></html>", &mut |_| true));
        assert!(html.feed_line(&format!("{marker}200"), &mut |_| true));
        assert!(matches!(
            html.finalize_event(true, "", None),
            Some(Event::Failed(_))
        ));

        // Redaction and random status markers.
        let m1 = make_status_marker();
        let m2 = make_status_marker();
        assert_ne!(m1, m2);
        assert!(m1.starts_with("__DROPPY_HTTP_") && m1.ends_with("__:"));
        let echoed = r#"{"error":{"message":"invalid key sk-secret-123"}}"#;
        assert_eq!(
            extract_error_message_redacted(echoed, Some("sk-secret-123")).as_deref(),
            Some("invalid key [redacted]")
        );
    }

    #[test]
    fn sse_event_dispatch_shrinks_large_data_buffer() {
        let mut event = SseEvent {
            name: "content_block_delta".into(),
            data: String::new(),
        };
        let large = "x".repeat(128 * 1024);
        assert_eq!(
            event.push(&format!(
                r#"{{"choices":[{{"delta":{{"content":"hi"}}}}],"pad":"{large}"}}"#
            )),
            SseOutcome::Ignore
        );
        assert!(event.data.capacity() > 64 * 1024);
        assert_eq!(event.dispatch(false, None), SseOutcome::Delta("hi".into()));
        assert!(event.name.is_empty());
        assert!(event.data.is_empty());
        assert!(event.data.capacity() < 64 * 1024);
        assert!(event.data.capacity() <= 4096);
    }

    #[test]
    fn redacts_secret_straddling_limit_across_json_and_sse() {
        let key = "sk-boundary-secret-0123456789-XYZ";
        let pad = "x".repeat(crate::policy::MAX_ERROR_CHARS - 8);
        let body = serde_json::json!({ "error": { "message": format!("{pad}{key}") } }).to_string();
        let redacted = extract_error_message_redacted(&body, Some(key)).unwrap();
        assert!(!redacted.contains("sk-boundary"), "{redacted}");

        let openai_sse = parse_openai_sse_data_redacted(&body, Some(key));
        assert!(matches!(openai_sse, SseOutcome::Error(ref m) if !m.contains("sk-boundary")));

        let anth_sse = parse_anthropic_sse_data_redacted("error", &body, Some(key));
        assert!(matches!(anth_sse, SseOutcome::Error(ref m) if !m.contains("sk-boundary")));

        let mut sse = SseState::new_redacted(false, "__M__:".into(), Some(key));
        let mut events = Vec::new();
        sse.feed_line(&format!("data: {body}"), &mut |e| {
            events.push(e);
            true
        });
        sse.feed_line("", &mut |e| {
            events.push(e);
            true
        });
        assert!(matches!(
            events.as_slice(),
            [Event::Failed(msg)] if !msg.contains("sk-boundary")
        ));

        let stderr = format!("{pad}{key}");
        let finalized = sse.finalize_event(false, &stderr, Some(key));
        assert!(finalized.is_none()); // saw_error already emitted redacted event
        let fresh_sse = SseState::new_redacted(false, "__M__:".into(), Some(key));
        assert!(matches!(
            fresh_sse.finalize_event(false, &stderr, Some(key)),
            Some(Event::Failed(msg)) if !msg.contains("sk-boundary")
        ));
    }

    #[test]
    fn curl_json_enforces_size_limit() {
        let mut buf = Vec::new();
        let mut w = CurlJson(&mut buf);
        let err = w.write(&vec![b'a'; MAX_REQUEST_BYTES + 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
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
