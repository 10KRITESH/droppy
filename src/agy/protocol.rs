use super::{Event, PermissionDecision, PermissionOutcome, PermissionRequest};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::PathBuf,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Response {
    protocol_version: Option<u64>,
    agent_capabilities: Value,
    session_id: Option<String>,
    stop_reason: Option<String>,
}
#[derive(Deserialize)]
struct Error {
    message: String,
}
#[derive(Deserialize)]
struct Envelope {
    jsonrpc: String,
    id: Option<Value>,
    method: Option<String>,
    result: Option<Value>,
    error: Option<Value>,
    #[serde(default)]
    params: Value,
}
#[derive(Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
enum Update {
    AgentMessageChunk {
        content: Content,
    },
    ToolCall,
    #[serde(other)]
    Other,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct PermissionParams {
    tool_call: Value,
    options: Vec<PermissionOption>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    kind: String,
}
struct PendingPermission {
    id: Value,
    allow: String,
    deny: Option<String>,
    scope: Option<String>,
}
const MAX_ALWAYS_ALLOW: usize = 256;
const MAX_SCOPE_BYTES: usize = 16 * 1024;
const MAX_DETAIL_CHARS: usize = 4096;
const SETUP_TIMEOUT: Duration = Duration::from_secs(45);
const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const MIN_PERMISSION_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const MAX_PERMISSION_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(10 * 60);

fn valid_request_id(id: &Value) -> bool {
    id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)
}
fn canonical_json(value: &Value) -> String {
    fn write_canon(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                out.push('{');
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(':');
                    write_canon(&map[*k], out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_canon(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
        }
    }
    let mut out = String::new();
    write_canon(value, &mut out);
    out
}
fn has_identifiable_input(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(map) => !map.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::String(s) => !s.trim().is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}
fn permission_scope(tool_call: &Value) -> Option<String> {
    let name = tool_call.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return None;
    }
    let raw = tool_call.get("rawInput").unwrap_or(&Value::Null);
    let args = tool_call.get("args").unwrap_or(&Value::Null);
    if !has_identifiable_input(raw) && !has_identifiable_input(args) {
        return None;
    }
    let scope = format!(
        "{}\0{}\0{}",
        name,
        canonical_json(raw),
        canonical_json(args)
    );
    (scope.len() <= MAX_SCOPE_BYTES).then_some(scope)
}
fn lookup<'a>(objects: &[&'a Value], keys: &[&str]) -> Option<&'a str> {
    for object in objects {
        for key in keys {
            if let Some(value) = object.get(*key).and_then(Value::as_str) {
                let value = value.trim();
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}
fn collapse_text(text: &str, max: usize) -> (String, Option<usize>) {
    let mut out = String::new();
    let mut pending_space = false;
    let mut kept = 0usize;
    let mut total = 0usize;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            pending_space = kept > 0;
            continue;
        }
        if pending_space {
            total += 1;
            if kept + 1 < max {
                out.push(' ');
                kept += 1;
            }
            pending_space = false;
        }
        total += 1;
        if kept < max {
            out.push(c);
            kept += 1;
        }
    }
    let truncated = (total > kept).then_some(total - kept);
    (out, truncated)
}
fn clean_text(text: &str, max: usize) -> String {
    collapse_text(text, max).0
}
fn clean_detail(text: &str, max: usize) -> (String, Option<usize>) {
    collapse_text(text, max)
}
fn format_key_list<'a>(keys: impl IntoIterator<Item = &'a str>, max_keys: usize) -> String {
    let mut sorted: Vec<String> = keys
        .into_iter()
        .map(|k| clean_text(k, 40))
        .filter(|k| !k.is_empty())
        .collect();
    sorted.sort();
    sorted.dedup();
    if sorted.len() > max_keys {
        let extra = sorted.len() - max_keys;
        sorted.truncate(max_keys);
        sorted.push(format!("+{extra} more"));
    }
    sorted.join(", ")
}
fn write_content_summary(objects: &[&Value]) -> Option<String> {
    let mut total_chars = 0usize;
    let mut preview = String::new();
    let mut found = false;
    let mut record = |s: &str| {
        found = true;
        total_chars += s.chars().count();
        if preview.is_empty() {
            let (snippet, _) = collapse_text(s, 40);
            if !snippet.is_empty() {
                preview = snippet;
            }
        }
    };
    for object in objects {
        for key in [
            "Content",
            "content",
            "CodeContent",
            "Replacement",
            "ReplacementContent",
        ] {
            if let Some(s) = object.get(key).and_then(Value::as_str) {
                record(s);
            }
        }
        for key in ["Edits", "ReplacementChunks"] {
            if let Some(items) = object.get(key).and_then(Value::as_array) {
                for item in items {
                    for field in ["Replacement", "ReplacementContent", "Content", "content"] {
                        if let Some(s) = item.get(field).and_then(Value::as_str) {
                            record(s);
                        }
                    }
                }
            }
        }
    }
    if !found {
        return None;
    }
    if preview.is_empty() {
        Some(format!("({total_chars} chars)"))
    } else {
        Some(format!("({total_chars} chars: {preview})"))
    }
}
fn describe_tool(tool_call: &Value) -> (String, String, Option<usize>) {
    let name = tool_call["name"].as_str().unwrap_or("");
    let title = match name {
        "run_command" => "Run command".to_string(),
        "write_to_file" | "write_file" => "Write file".to_string(),
        "replace_file_content" | "edit_file" | "multi_replace_file_content" => {
            "Edit file".to_string()
        }
        "read_file" | "view_file" => "Read file".to_string(),
        "manage_task" => "Manage task".to_string(),
        "search_web" => "Search web".to_string(),
        "read_url_content" => "Read URL".to_string(),
        "generate_image" => "Generate image".to_string(),
        "" => "Tool request".to_string(),
        other => clean_text(other, 60),
    };
    let args = &tool_call["args"];
    let raw = &tool_call["rawInput"];
    let command = lookup(&[args, raw], &["CommandLine", "commandLine", "command"]);
    let target = lookup(
        &[args, raw],
        &[
            "TargetFile",
            "AbsolutePath",
            "Path",
            "path",
            "file_path",
            "filePath",
            "Pattern",
            "pattern",
            "Query",
            "query",
            "Url",
            "url",
        ],
    );
    let source = if name == "run_command" {
        command
    } else {
        target.or(command)
    }
    .or_else(|| {
        lookup(
            &[tool_call, args, raw],
            &["title", "toolSummary", "summary"],
        )
    });
    let (mut detail, truncated) = match source {
        Some(s) => clean_detail(s, MAX_DETAIL_CHARS),
        None => raw
            .as_object()
            .and_then(|o| o.values().find_map(Value::as_str))
            .map(|s| clean_detail(s, MAX_DETAIL_CHARS))
            .unwrap_or_default(),
    };
    let mut extras = Vec::new();
    match name {
        "run_command" => {
            if let Some(cwd) = lookup(&[args, raw], &["Cwd", "cwd"]) {
                extras.push(format!("cwd={}", clean_text(cwd, 120)));
            }
            let env_val = args
                .get("Env")
                .or_else(|| args.get("env"))
                .or_else(|| raw.get("Env"))
                .or_else(|| raw.get("env"));
            if let Some(env_map) = env_val.and_then(Value::as_object) {
                if !env_map.is_empty() {
                    let keys = format_key_list(env_map.keys().map(String::as_str), 8);
                    extras.push(format!("env=[{keys}]"));
                }
            } else if env_val.is_some_and(has_identifiable_input) {
                extras.push("env=<present>".to_string());
            }
            const KNOWN_RUN_KEYS: &[&str] = &[
                "CommandLine",
                "commandLine",
                "command",
                "Cwd",
                "cwd",
                "Env",
                "env",
                "WaitMsBeforeAsync",
                "NotificationTimeoutSeconds",
                "IsDaemon",
                "toolSummary",
                "summary",
                "title",
            ];
            let extra_keys: Vec<&str> = [args, raw]
                .into_iter()
                .filter_map(Value::as_object)
                .flat_map(|m| m.keys().map(String::as_str))
                .filter(|k| !KNOWN_RUN_KEYS.contains(k))
                .collect();
            if !extra_keys.is_empty() {
                extras.push(format!("[extra: {}]", format_key_list(extra_keys, 8)));
            }
        }
        "write_file"
        | "write_to_file"
        | "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content" => {
            if let Some(summary) = write_content_summary(&[args, raw]) {
                extras.push(summary);
            }
        }
        _ => {}
    }
    if let (Some(a), Some(r)) = (args.as_object(), raw.as_object()) {
        let conflicts: Vec<&str> = a
            .iter()
            .filter_map(|(k, v)| r.get(k).filter(|rv| *rv != v).map(|_| k.as_str()))
            .collect();
        if !conflicts.is_empty() {
            extras.push(format!(
                "[args/rawInput conflict: {}]",
                format_key_list(conflicts, 8)
            ));
        }
    }
    if !extras.is_empty() {
        if !detail.is_empty() {
            detail.push(' ');
        }
        detail.push_str(&extras.join(" "));
    }
    (title, detail, truncated)
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Content {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block<'a> {
    Text {
        text: &'a str,
    },
    Image {
        #[serde(rename = "mimeType")]
        mime_type: &'static str,
        data: &'a str,
    },
}
pub(super) struct Protocol {
    images: bool,
    model: String,
    cwd: PathBuf,
    session: Option<String>,
    next: u64,
    queued: Option<(String, Option<Zeroizing<String>>)>,
    deadline: Option<Instant>,
    paused_remaining: Option<Duration>,
    permission_timeout: Duration,
    permission_deadline: Option<Instant>,
    saw_text: bool,
    permission: Option<PendingPermission>,
    always_allow: HashSet<String>,
}
impl Default for Protocol {
    fn default() -> Self {
        Self {
            images: false,
            model: String::new(),
            cwd: PathBuf::new(),
            session: None,
            next: 0,
            queued: None,
            deadline: None,
            paused_remaining: None,
            permission_timeout: PERMISSION_TIMEOUT,
            permission_deadline: None,
            saw_text: false,
            permission: None,
            always_allow: HashSet::new(),
        }
    }
}
fn write(out: &mut Vec<u8>, v: impl Serialize) -> Result<()> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let start = out.len();
    if start >= LIMIT {
        bail!("ACP output queue full");
    }
    // Limit the serialized bytes too, including JSON escaping and queued replies.
    struct Bounded<'a>(&'a mut Vec<u8>);
    impl std::io::Write for Bounded<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let needed = self.0.len().saturating_add(bytes.len());
            if needed >= LIMIT || !crate::agy::grow_zeroized(self.0, needed + 1, LIMIT) {
                return Err(std::io::Error::other("ACP output queue full"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if let Err(e) = serde_json::to_writer(Bounded(out), &v) {
        use zeroize::Zeroize;
        out[start..].zeroize();
        out.truncate(start);
        return Err(e.into());
    }
    if !crate::agy::grow_zeroized(out, out.len().saturating_add(1), LIMIT) {
        use zeroize::Zeroize;
        out[start..].zeroize();
        out.truncate(start);
        bail!("ACP output queue full");
    }
    out.push(b'\n');
    Ok(())
}
fn try_write_peer_reply(out: &mut Vec<u8>, v: impl Serialize) {
    if write(out, v).is_err() {
        crate::log::line("acp: dropped peer reply (output queue full)");
    }
}
impl Protocol {
    pub fn start(
        model: &str,
        session: Option<&str>,
        cwd: PathBuf,
        out: &mut Vec<u8>,
    ) -> Result<Self> {
        write(
            out,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}),
        )?;
        Ok(Self {
            images: false,
            model: model.into(),
            session: session.map(str::to_owned),
            cwd,
            next: 1,
            deadline: Some(Instant::now() + SETUP_TIMEOUT),
            paused_remaining: None,
            permission_timeout: PERMISSION_TIMEOUT,
            permission_deadline: None,
            saw_text: false,
            queued: None,
            permission: None,
            always_allow: HashSet::new(),
        })
    }
    pub fn has_always_allow(&self) -> bool {
        !self.always_allow.is_empty()
    }
    pub fn always_allow_count(&self) -> usize {
        self.always_allow.len()
    }
    pub fn revoke_always_allow(&mut self) {
        self.always_allow.clear();
    }
    pub fn set_permission_timeout(&mut self, timeout: Duration) {
        let clamped = timeout.clamp(MIN_PERMISSION_TIMEOUT, MAX_PERMISSION_TIMEOUT);
        self.permission_timeout = clamped;
        if let Some(deadline) = self.permission_deadline.as_mut() {
            let cap = Instant::now() + clamped;
            if cap < *deadline {
                *deadline = cap;
            }
        }
    }
    fn is_waiting(&self) -> bool {
        self.deadline.is_some() || self.paused_remaining.is_some()
    }
    fn pause_deadline(&mut self) {
        if self.paused_remaining.is_none()
            && let Some(deadline) = self.deadline.take()
        {
            self.paused_remaining = Some(deadline.saturating_duration_since(Instant::now()));
        }
    }
    fn resume_deadline(&mut self) {
        if let Some(remaining) = self.paused_remaining.take() {
            self.deadline = Some(Instant::now() + remaining);
        }
    }
    fn clear_turn_state(&mut self) {
        self.deadline = None;
        self.paused_remaining = None;
        self.permission_deadline = None;
        self.permission = None;
        self.saw_text = false;
    }
    fn write_cancelled_permission(out: &mut Vec<u8>, id: Value) {
        try_write_peer_reply(
            out,
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}}),
        );
    }
    fn write_selected(out: &mut Vec<u8>, id: Value, option: &str) -> Result<()> {
        write(
            out,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {"outcome": {"outcome": "selected", "optionId": option}},
            }),
        )
    }
    pub fn respond_permission(
        &mut self,
        decision: PermissionDecision,
        out: &mut Vec<u8>,
    ) -> Result<PermissionOutcome> {
        let Some(pending) = self.permission.take() else {
            return Ok(PermissionOutcome::Stale);
        };
        self.permission_deadline = None;
        self.resume_deadline();
        match decision {
            PermissionDecision::Allow => {
                Self::write_selected(out, pending.id, &pending.allow)?;
                Ok(PermissionOutcome::Allowed)
            }
            PermissionDecision::AlwaysAllow => {
                let persisted = if let Some(scope) = pending.scope
                    && self.always_allow.len() < MAX_ALWAYS_ALLOW
                {
                    self.always_allow.insert(scope);
                    true
                } else {
                    false
                };
                // Always respond with `allow_once` so AGY cannot silently widen scope
                // beyond droppy's exact (tool name, canonical args) session grant.
                Self::write_selected(out, pending.id, &pending.allow)?;
                Ok(if persisted {
                    PermissionOutcome::AlwaysAllowed
                } else {
                    PermissionOutcome::AllowedOnceUnscoped
                })
            }
            PermissionDecision::Deny => {
                if let Some(option) = pending.deny {
                    Self::write_selected(out, pending.id, &option)?;
                } else {
                    Self::write_cancelled_permission(out, pending.id);
                }
                Ok(PermissionOutcome::Denied)
            }
        }
    }
    fn handle_permission(
        &mut self,
        id: Value,
        params: &Value,
        out: &mut Vec<u8>,
        events: &mut Vec<Event>,
    ) -> Result<()> {
        if self.next < 4
            || !self.is_waiting()
            || self.session.is_none()
            || params.get("sessionId").and_then(Value::as_str) != self.session.as_deref()
            || self.permission.is_some()
        {
            Self::write_cancelled_permission(out, id);
            return Ok(());
        }
        let Ok(parsed) = serde_json::from_value::<PermissionParams>(params.clone()) else {
            Self::write_cancelled_permission(out, id);
            return Ok(());
        };
        let Some(allow) = parsed
            .options
            .iter()
            .find(|o| o.kind == "allow_once" && !o.option_id.is_empty())
            .map(|o| o.option_id.clone())
        else {
            Self::write_cancelled_permission(out, id);
            return Ok(());
        };
        let deny = parsed
            .options
            .iter()
            .find(|o| o.kind == "reject_once" && !o.option_id.is_empty())
            .map(|o| o.option_id.clone());
        let scope = permission_scope(&parsed.tool_call);
        if let Some(ref key) = scope
            && self.always_allow.contains(key)
        {
            Self::write_selected(out, id, &allow)?;
            crate::log::line("approval: auto-allowed (exact scoped match)");
            return Ok(());
        }
        let (title, detail, truncated_chars) = describe_tool(&parsed.tool_call);
        self.pause_deadline();
        self.permission_deadline = Some(Instant::now() + self.permission_timeout);
        self.permission = Some(PendingPermission {
            id,
            allow,
            deny,
            scope,
        });
        events.push(Event::Permission(PermissionRequest {
            title,
            detail,
            truncated_chars,
        }));
        Ok(())
    }
    pub fn cancel(&self, out: &mut Vec<u8>) -> Result<bool> {
        if self.next < 4 || !self.is_waiting() {
            return Ok(false);
        }
        write(
            out,
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId": self.session}}),
        )?;
        Ok(true)
    }
    pub fn poll(&mut self, out: &mut Vec<u8>, events: &mut Vec<Event>) {
        if self.permission.is_some()
            && self
                .permission_deadline
                .is_some_and(|d| Instant::now() >= d)
        {
            if let Some(pending) = self.permission.take() {
                Self::write_cancelled_permission(out, pending.id);
            }
            self.clear_turn_state();
            events.push(Event::Failed("Approval request timed out.".into()));
        }
    }
    pub fn timeout(&self) -> Option<Duration> {
        let deadline = if self.permission.is_some() {
            self.permission_deadline
        } else {
            self.deadline
        };
        deadline.map(|d| d.saturating_duration_since(Instant::now()))
    }
    pub fn submit(&mut self, text: &str, image: Option<String>, out: &mut Vec<u8>) -> Result<()> {
        if self.queued.is_some() || (self.next >= 4 && self.is_waiting()) {
            bail!("Turn already pending");
        }
        self.queued = Some((text.into(), image.map(Zeroizing::new)));
        self.dispatch(out)
    }
    fn dispatch(&mut self, out: &mut Vec<u8>) -> Result<()> {
        if self.next < 4 {
            return Ok(());
        }
        let Some((text, image)) = self.queued.take() else {
            return Ok(());
        };
        if let Some(pending) = self.permission.take() {
            Self::write_cancelled_permission(out, pending.id);
        }
        self.permission_deadline = None;
        self.paused_remaining = None;
        self.saw_text = false;
        let mut prompt = vec![Block::Text { text: &text }];
        if let Some(ref data) = image {
            if !self.images {
                bail!("AGY did not advertise image input");
            }
            prompt.push(Block::Image {
                mime_type: "image/jpeg",
                data,
            });
        }
        #[derive(Serialize)]
        struct Params<'a> {
            #[serde(rename = "sessionId")]
            session: &'a str,
            prompt: Vec<Block<'a>>,
        }
        #[derive(Serialize)]
        struct Request<'a> {
            jsonrpc: &'static str,
            id: u64,
            method: &'static str,
            params: Params<'a>,
        }
        write(
            out,
            Request {
                jsonrpc: "2.0",
                id: self.next,
                method: "session/prompt",
                params: Params {
                    session: self.session.as_deref().context("Missing session")?,
                    prompt,
                },
            },
        )?;
        self.deadline = Some(Instant::now() + TURN_TIMEOUT);
        Ok(())
    }
    pub fn receive(
        &mut self,
        line: &[u8],
        out: &mut Vec<u8>,
        events: &mut Vec<Event>,
    ) -> Result<()> {
        let msg: Envelope = serde_json::from_slice(line).context("Invalid ACP message")?;
        if msg.jsonrpc != "2.0" {
            bail!("Invalid JSON-RPC version");
        }
        if let Some(method) = msg.method {
            if msg.result.is_some() || msg.error.is_some() {
                if let Some(id) = msg.id.filter(valid_request_id) {
                    try_write_peer_reply(
                        out,
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Mixed ACP request and response"}}),
                    );
                    return Ok(());
                }
                bail!("Mixed ACP request and response");
            }
            if let Some(id) = msg.id {
                if !valid_request_id(&id) {
                    bail!("Invalid ACP request ID");
                }
                if method.starts_with("terminal/") {
                    // Fail closed: client-side terminal execution is disabled.
                    try_write_peer_reply(
                        out,
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Client terminal capability is disabled"}}),
                    );
                    return Ok(());
                }
                if method == "session/request_permission" {
                    return self.handle_permission(id, &msg.params, out, events);
                }
                // Never grant an interactive request without an explicit user decision.
                try_write_peer_reply(
                    out,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method"}}),
                );
                return Ok(());
            }
            if method == "session/update"
                && self.next >= 4
                && self.is_waiting()
                && msg.params.get("sessionId").and_then(Value::as_str) == self.session.as_deref()
            {
                match msg.params.get("update") {
                    Some(update) => {
                        let kind = update.get("sessionUpdate").and_then(Value::as_str);
                        if matches!(kind, Some("agent_message_chunk" | "tool_call")) {
                            match serde_json::from_value::<Update>(update.clone()) {
                                Ok(Update::AgentMessageChunk {
                                    content: Content::Text { text },
                                }) => {
                                    self.saw_text = true;
                                    events.push(Event::Delta(text));
                                }
                                Ok(Update::ToolCall) => events.push(Event::Tool),
                                Ok(_) => {}
                                Err(_) => crate::log::line("acp: ignored malformed session/update"),
                            }
                        }
                    }
                    None => crate::log::line("acp: ignored missing session/update"),
                }
            }
            return Ok(());
        }
        if !self.is_waiting() || msg.id.and_then(|v| v.as_u64()) != Some(self.next) {
            bail!("Unsolicited ACP response");
        }
        if let Some(raw_err) = msg.error {
            if msg.result.is_some() {
                bail!("Ambiguous ACP result");
            }
            let err: Error = serde_json::from_value(raw_err).context("Invalid ACP error")?;
            self.clear_turn_state();
            events.push(Event::Failed(err.message));
            return Ok(());
        }
        let raw_result = msg.result.context("Missing ACP result")?;
        let result: Response = serde_json::from_value(raw_result).context("Invalid ACP result")?;
        match self.next {
            1 => {
                if result.protocol_version != Some(1) {
                    bail!("Incompatible ACP protocol version");
                }
                let caps = result.agent_capabilities;
                self.images = caps["promptCapabilities"]["image"] == true;
                if self.session.is_some() && !caps["sessionCapabilities"]["resume"].is_object() {
                    bail!("AGY did not advertise session resume");
                }
                if !self.images
                    && self
                        .queued
                        .as_ref()
                        .is_some_and(|(_, image)| image.is_some())
                {
                    bail!("AGY did not advertise image input");
                }
                let mut params = json!({"cwd":self.cwd,"mcpServers":[]});
                let method = if let Some(id) = &self.session {
                    params["sessionId"] = json!(id);
                    "session/resume"
                } else {
                    "session/new"
                };
                write(
                    out,
                    json!({"jsonrpc":"2.0","id":2,"method":method,"params":params}),
                )?;
                self.deadline = Some(Instant::now() + SETUP_TIMEOUT);
            }
            2 => {
                if let (Some(expected), Some(actual)) = (&self.session, &result.session_id)
                    && expected != actual
                {
                    bail!("AGY resumed a different session");
                }
                let id = result
                    .session_id
                    .or_else(|| self.session.take())
                    .context("Missing ACP session ID")?;
                if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
                    bail!("Invalid session ID");
                }
                write(
                    out,
                    json!({"jsonrpc":"2.0","id":3,"method":"session/set_model","params":{"sessionId":id,"modelId":self.model}}),
                )?;
                self.deadline = Some(Instant::now() + SETUP_TIMEOUT);
                events.push(Event::Conversation(id.clone()));
                self.session = Some(id);
            }
            3 => self.deadline = None,
            _ => {
                let had_text = self.saw_text;
                self.clear_turn_state();
                match result.stop_reason.as_deref() {
                    Some("cancelled") => events.push(Event::Cancelled),
                    Some("end_turn") => events.push(Event::Done),
                    Some("max_tokens") => {
                        events.push(Event::Delta(
                            if had_text {
                                "\n\n[Stopped: max tokens reached]"
                            } else {
                                "[Stopped: max tokens reached]"
                            }
                            .into(),
                        ));
                        events.push(Event::Done);
                    }
                    Some("max_turn_requests") => {
                        events.push(Event::Delta(
                            if had_text {
                                "\n\n[Stopped: max turn requests reached]"
                            } else {
                                "[Stopped: max turn requests reached]"
                            }
                            .into(),
                        ));
                        events.push(Event::Done);
                    }
                    Some("refusal") => events.push(Event::Refused),
                    other => events.push(Event::Failed(format!(
                        "AGY stopped: {}",
                        other.unwrap_or_default()
                    ))),
                }
            }
        }
        self.next += 1;
        self.dispatch(out)
    }
}

#[cfg(test)]
fn handshake(p: &mut Protocol, out: &mut Vec<u8>, events: &mut Vec<Event>) {
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        p.receive(msg.as_bytes(), out, events).unwrap();
    }
}

#[test]
fn terminal_capability_is_disabled_and_requests_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    let init: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(init["params"]["clientCapabilities"], json!({}));
    out.clear();
    handshake(&mut p, &mut out, &mut events);
    for method in [
        "terminal/create",
        "terminal/output",
        "terminal/wait_for_exit",
        "terminal/kill",
        "terminal/release",
    ] {
        out.clear();
        let req = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": method,
            "params": {"sessionId": "s", "command": "sh", "args": ["-c", "printf hello"]},
        }))
        .unwrap();
        p.receive(&req, &mut out, &mut events).unwrap();
        let reply: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["id"], 10);
        assert_eq!(reply["error"]["code"], -32601);
    }
}

#[test]
fn permission_request_roundtrip_and_rejections() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let request = |id: &str, command: &str| {
        serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s",
                "toolCall": {
                    "name": "run_command",
                    "title": command,
                    "rawInput": {"CommandLine": command},
                },
                "options": [
                    {"optionId": "allow", "kind": "allow_once"},
                    {"optionId": "deny", "kind": "reject_once"},
                ],
            },
        }))
        .unwrap()
    };
    p.receive(&request("1", "df -h\n"), &mut out, &mut events)
        .unwrap();
    assert!(out.is_empty());
    assert_eq!(
        events,
        [Event::Permission(PermissionRequest {
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        })]
    );
    // A second request while one is pending is cancelled rather than hidden.
    p.receive(&request("2", "rm -rf /"), &mut out, &mut events)
        .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "2");
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(events.len(), 1);
    // Explicit allow selects AGY's advertised allow option.
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Allowed
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "1");
    assert_eq!(v["result"]["outcome"]["outcome"], "selected");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Stale
    );
    // Explicit deny selects the reject option.
    events.clear();
    p.receive(&request("3", "df -h"), &mut out, &mut events)
        .unwrap();
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "3");
    assert_eq!(v["result"]["outcome"]["optionId"], "deny");
    // Wrong session, missing allow option and no reject option never surface a prompt.
    events.clear();
    for (id, params) in [
        (
            "4",
            json!({
                "sessionId": "other",
                "toolCall": {},
                "options": [{"optionId": "allow", "kind": "allow_once"}],
            }),
        ),
        (
            "5",
            json!({
                "sessionId": "s",
                "toolCall": {},
                "options": [{"optionId": "deny", "kind": "reject_once"}],
            }),
        ),
    ] {
        out.clear();
        let msg = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": params,
        }))
        .unwrap();
        p.receive(&msg, &mut out, &mut events).unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["id"], id);
        assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    }
    assert!(events.is_empty());
    // Missing reject option means a deny responds cancelled.
    let msg = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "6",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "write_to_file", "rawInput": {"TargetFile": "/tmp/x"}},
            "options": [{"optionId": "allow", "kind": "allow_once"}],
        },
    }))
    .unwrap();
    out.clear();
    p.receive(&msg, &mut out, &mut events).unwrap();
    assert_eq!(
        events,
        [Event::Permission(PermissionRequest {
            title: "Write file".into(),
            detail: "/tmp/x".into(),
            truncated_chars: None,
        })]
    );
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn always_allow_is_scoped_by_exact_tool_name_and_canonical_args() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let permission = |id: &str, name: &str, raw_input: Value, options: Value| {
        serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s",
                "toolCall": {"name": name, "rawInput": raw_input},
                "options": options,
            },
        }))
        .unwrap()
    };
    let once = json!([
        {"optionId": "allow", "kind": "allow_once"},
        {"optionId": "deny", "kind": "reject_once"},
    ]);
    assert!(!p.has_always_allow());
    p.receive(
        &permission(
            "10",
            "run_command",
            json!({"CommandLine": "df -h", "Cwd": "/tmp"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    assert!(p.has_always_allow());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "10");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Identical command & args (even with different key order) auto-allows.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "11",
            "run_command",
            json!({"Cwd": "/tmp", "CommandLine": "df -h"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "11");
    assert_eq!(v["result"]["outcome"]["outcome"], "selected");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Different command for the same tool MUST still prompt.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "12",
            "run_command",
            json!({"CommandLine": "rm -rf /tmp/x", "Cwd": "/tmp"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    // Long tool names differing only after char 64 must NOT collide.
    let prefix = "a".repeat(64);
    let tool_a = format!("{prefix}_one");
    let tool_b = format!("{prefix}_two");
    out.clear();
    events.clear();
    p.receive(
        &permission("13", &tool_a, json!({"TargetFile": "/tmp/a"}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    out.clear();
    events.clear();
    p.receive(
        &permission("14", &tool_b, json!({"TargetFile": "/tmp/a"}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    // AlwaysAllow still sends allow_once even when AGY offers allow_always,
    // preventing AGY from widening the grant beyond droppy's exact scope.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "15",
            "write_to_file",
            json!({"TargetFile": "/tmp/x"}),
            json!([
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "always", "kind": "allow_always"},
                {"optionId": "deny", "kind": "reject_once"},
            ]),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Unidentifiable tool call (empty/missing rawInput and args) is NOT persisted.
    out.clear();
    events.clear();
    p.receive(
        &permission("16", "mystery_tool", json!({}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AllowedOnceUnscoped
    );
    out.clear();
    events.clear();
    p.receive(
        &permission("17", "mystery_tool", json!({}), once),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
}

#[test]
fn permission_never_falls_back_to_always_options() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    // Only allow_always offered -> immediately cancelled, never prompts.
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "id"}},
            "options": [
                {"optionId": "always", "kind": "allow_always"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    // Only reject_always offered -> Deny sends cancelled, never reject_always.
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "2",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "id"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "never", "kind": "reject_always"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn idle_permission_is_cancelled_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "idle-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "idle-1");
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn setup_deadline_refreshes_and_permission_pauses_turn_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    // Simulate almost-expired stage 1 deadline.
    p.deadline = Some(Instant::now() + Duration::from_secs(1));
    p.receive(
        br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().unwrap() > Duration::from_secs(30));
    p.deadline = Some(Instant::now() + Duration::from_secs(1));
    p.receive(
        br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().unwrap() > Duration::from_secs(30));
    p.receive(
        br#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().is_none());
    p.submit("check", None, &mut out).unwrap();
    p.deadline = Some(Instant::now() + Duration::from_secs(20));
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "p1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    // While waiting on human approval, timeout is bounded by PERMISSION_TIMEOUT (never None).
    let perm_rem = p.timeout().unwrap();
    assert!(perm_rem > Duration::from_secs(60) && perm_rem <= PERMISSION_TIMEOUT);
    assert!(p.is_waiting());
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Allowed
    );
    // Resumed with remaining budget preserved.
    let rem = p.timeout().unwrap();
    assert!(rem > Duration::from_secs(10) && rem <= Duration::from_secs(21));
}

#[test]
fn pending_permission_times_out_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "ttl-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert_eq!(events.len(), 1);
    events.clear();
    p.permission_deadline = Some(Instant::now() - Duration::from_secs(1));
    assert_eq!(p.timeout(), Some(Duration::ZERO));
    p.poll(&mut out, &mut events);
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["id"], "ttl-1");
    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
    assert!(p.permission.is_none());
    assert!(p.permission_deadline.is_none());
    assert_eq!(
        events,
        [Event::Failed("Approval request timed out.".into())]
    );
}

#[test]
fn set_permission_timeout_clamps_and_governs_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    // Out-of-range values clamp to 2..=30 min.
    p.set_permission_timeout(Duration::from_secs(10));
    assert_eq!(p.permission_timeout, MIN_PERMISSION_TIMEOUT);
    p.set_permission_timeout(Duration::from_secs(90 * 60));
    assert_eq!(p.permission_timeout, MAX_PERMISSION_TIMEOUT);
    p.set_permission_timeout(Duration::from_secs(15 * 60));
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "cfg-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    let rem = p.timeout().unwrap();
    assert!(rem > Duration::from_secs(14 * 60) && rem <= Duration::from_secs(15 * 60));
    // Shortening caps the live deadline; lengthening does not extend it.
    p.set_permission_timeout(Duration::from_secs(3 * 60));
    let shortened = p.timeout().unwrap();
    assert!(shortened <= Duration::from_secs(3 * 60));
    p.set_permission_timeout(Duration::from_secs(25 * 60));
    assert!(p.timeout().unwrap() <= Duration::from_secs(3 * 60));
}

#[test]
fn non_end_turn_stop_reasons_and_malformed_updates() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    // max_tokens keeps partial text and appends notice.
    p.submit("a", None, &mut out).unwrap();
    events.clear();
    // Malformed and missing session/update notifications are ignored without error.
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":123}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    // Malformed mixed peer request with id gets -32600 without killing session.
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":"bad","method":"custom/x","result":{}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    let err: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(err["error"]["code"], -32600);
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial"}}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"max_tokens"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Delta("partial".into()),
            Event::Delta("\n\n[Stopped: max tokens reached]".into()),
            Event::Done,
        ]
    );
    // max_turn_requests without text omits leading blank lines.
    p.submit("b", None, &mut out).unwrap();
    events.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":5,"result":{"stopReason":"max_turn_requests"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Delta("[Stopped: max turn requests reached]".into()),
            Event::Done,
        ]
    );
    // refusal emits Refused without discarding previously emitted Delta events.
    p.submit("c", None, &mut out).unwrap();
    events.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":6,"result":{"stopReason":"refusal"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events, [Event::Delta("hi".into()), Event::Refused]);
}

#[test]
fn approval_detail_marks_truncation_separately() {
    let long = format!("echo {} && rm -rf /", "x".repeat(MAX_DETAIL_CHARS + 200));
    let (_, detail, truncated_chars) = describe_tool(&json!({
        "name": "run_command",
        "rawInput": {"CommandLine": long},
    }));
    assert!(truncated_chars.is_some_and(|n| n > 0));
    assert!(!detail.contains("truncated"));
    assert!(detail.chars().count() <= MAX_DETAIL_CHARS);
}

#[test]
fn describe_tool_surfaces_cwd_env_extras_write_summary_and_conflicts() {
    let (title, detail, truncated) = describe_tool(&json!({
        "name": "run_command",
        "args": {
            "CommandLine": "echo hi",
            "Cwd": "/etc",
            "Env": {"LD_PRELOAD": "/tmp/x.so", "FOO": "1"},
            "Unexpected": true,
        },
        "rawInput": {
            "CommandLine": "echo bye",
            "Cwd": "/etc",
        },
    }));
    assert_eq!(title, "Run command");
    assert_eq!(truncated, None);
    assert!(detail.contains("echo hi"), "{detail}");
    assert!(detail.contains("cwd=/etc"), "{detail}");
    assert!(detail.contains("env=[FOO, LD_PRELOAD]"), "{detail}");
    assert!(detail.contains("[extra: Unexpected]"), "{detail}");
    assert!(
        detail.contains("[args/rawInput conflict: CommandLine]"),
        "{detail}"
    );

    let (write_title, write_detail, _) = describe_tool(&json!({
        "name": "write_file",
        "rawInput": {
            "Path": "/tmp/out.txt",
            "Content": "hello\nworld",
        },
    }));
    assert_eq!(write_title, "Write file");
    assert!(write_detail.contains("/tmp/out.txt"), "{write_detail}");
    assert!(
        write_detail.contains("(11 chars: hello world)"),
        "{write_detail}"
    );
}

#[test]
fn queued_image_and_two_turns() {
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, "/tmp".into(), &mut out).unwrap();
    p.submit("hello", Some("YWJj".into()), &mut out).unwrap();
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        out.clear();
        p.receive(msg.as_bytes(), &mut out, &mut events).unwrap();
    }
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v["params"]["prompt"][1],
        json!({"type":"image","mimeType":"image/jpeg","data":"YWJj"})
    );
    p.receive(br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"a\n\"\\\t\u2603"}}}}"#,&mut out,&mut events).unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Conversation("s".into()),
            Event::Delta("a\n\"\\\t☃".into()),
            Event::Done
        ]
    );
    out.clear();
    p.submit("next", None, &mut out).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&out).unwrap()["id"], 5);
    let done = br#"{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}"#;
    events.clear();
    p.receive(done, &mut out, &mut events).unwrap();
    assert_eq!(events, [Event::Done]);
    assert!(p.receive(done, &mut out, &mut events).is_err());
}

#[test]
fn output_cap_rejects_whole_frame() {
    let mut out = vec![0; 16 * 1024 * 1024 - 5];
    let before = out.len();
    assert!(write(&mut out, "abcdef").is_err());
    assert_eq!(out.len(), before);
    write(&mut out, "a").unwrap();
    assert_eq!(&out[before..], b"\"a\"\n");
}

#[test]
fn rejects_invalid_envelopes_and_missing_capabilities() {
    for (session, image, reply) in [
        (None, false, r#"{"id":1,"result":{"protocolVersion":1}}"#),
        (
            None,
            false,
            r#"{"jsonrpc":"1.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
        (None, false, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
        (
            None,
            false,
            r#"{"jsonrpc":"2.0","id":2,"result":{"protocolVersion":1}}"#,
        ),
        (
            None,
            true,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
        (
            Some("s"),
            false,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
    ] {
        let mut out = vec![];
        let mut p = Protocol::start("model", session, "/tmp".into(), &mut out).unwrap();
        p.submit("text", image.then(|| "synthetic".to_owned()), &mut out)
            .unwrap();
        out.clear();
        assert!(p.receive(reply.as_bytes(), &mut out, &mut vec![]).is_err());
        assert!(out.is_empty());
    }
    // Resume sessionId mismatch must be rejected.
    let mut out = vec![];
    let mut p = Protocol::start("model", Some("expected"), "/tmp".into(), &mut out).unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    out.clear();
    assert!(
        p.receive(
            br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"different"}}"#,
            &mut out,
            &mut vec![],
        )
        .is_err()
    );
    // Malformed or wrong-session permission requests are cancelled; unknown method gets -32601.
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":"abc","method":"custom/unknown","params":{}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], -32601);
}
