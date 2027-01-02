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
        if crate::config::has_bidi_control(c) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            pending_space = kept > 0;
            continue;
        }
        if pending_space {
            total += 1;
            if kept < max {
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
fn tool_info_from_update(update: &Value) -> Option<crate::agy::ToolInfo> {
    let raw_name = update
        .get("name")
        .or_else(|| update.get("tool"))
        .or_else(|| update.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let title = update
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let lower = raw_name.to_ascii_lowercase();
    let verb = if lower.contains("read") || lower.contains("view") {
        "Read"
    } else if lower.contains("edit") || lower.contains("replace") {
        "Edited"
    } else if lower.contains("write") || lower.contains("create") {
        "Wrote"
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("find") {
        "Searched"
    } else if lower.contains("command") || lower.contains("bash") || lower.contains("exec") {
        "Ran"
    } else if lower.contains("fetch") || lower.contains("url") {
        "Fetched"
    } else if !title.is_empty() {
        let tl = title.to_ascii_lowercase();
        if tl.starts_with("read") {
            "Read"
        } else if tl.starts_with("edit") || tl.starts_with("update") {
            "Edited"
        } else if tl.starts_with("run") || tl.starts_with("exec") {
            "Ran"
        } else if tl.starts_with("search") || tl.starts_with("find") || tl.starts_with("grep") {
            "Searched"
        } else if tl.starts_with("write") || tl.starts_with("create") {
            "Wrote"
        } else {
            "Used"
        }
    } else if !raw_name.is_empty() {
        "Used"
    } else {
        return None;
    };
    let args = update.get("args").unwrap_or(&Value::Null);
    let raw = update.get("rawInput").unwrap_or(&Value::Null);
    let target = if lower.contains("command") || verb == "Ran" {
        lookup(&[args, raw], &["CommandLine", "commandLine", "command"])
    } else {
        lookup(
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
                "CommandLine",
                "commandLine",
                "command",
            ],
        )
    }
    .or_else(|| (!title.is_empty()).then_some(title))
    .or_else(|| (!raw_name.is_empty()).then_some(raw_name))?;
    let raw_command = if !raw_name.is_empty() && verb_source_is_cmd(raw_name, target) {
        clean_text(target, 160)
    } else if !raw_name.is_empty() {
        clean_text(raw_name, 80)
    } else {
        clean_text(title, 120)
    };
    let args_preview = if args.is_object() {
        clean_text(&args.to_string(), 200)
    } else if raw.is_object() {
        clean_text(&raw.to_string(), 200)
    } else {
        String::new()
    };
    let (human_verb, human_target) =
        crate::agy::humanize_tool_label(if !raw_name.is_empty() { raw_name } else { verb }, target);
    Some(crate::agy::ToolInfo {
        verb: human_verb,
        target: clean_text(&human_target, 48),
        raw_command,
        args_preview,
    })
}

fn verb_source_is_cmd(raw_name: &str, target: &str) -> bool {
    let lower = raw_name.to_ascii_lowercase();
    (lower.contains("command") || lower.contains("bash") || lower.contains("exec"))
        && !target.trim().is_empty()
}

fn describe_tool(tool_call: &Value) -> (String, String, Option<usize>) {
    let name = tool_call["name"].as_str().unwrap_or("").trim();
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
            for key in ["CommandLine", "commandLine", "command"] {
                let bad_args = args.get(key).is_some_and(|v| !v.is_string());
                let bad_raw = raw.get(key).is_some_and(|v| !v.is_string());
                if bad_args || bad_raw {
                    extras.push(format!("[non-string {key}]"));
                    break;
                }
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
        "manage_task" => {
            if let Some(action) = lookup(&[args, raw], &["Action", "action"]) {
                extras.push(format!("action={}", clean_text(action, 40)));
            }
            if let Some(task_id) = lookup(&[args, raw], &["TaskId", "taskId", "task_id"]) {
                extras.push(format!("task_id={}", clean_text(task_id, 60)));
            }
            if let Some(input) = lookup(&[args, raw], &["Input", "input"]) {
                extras.push(format!("input={}", clean_text(input, 120)));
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
        let mut all_conflicts = Vec::new();
        for (k, v) in a {
            if let Some(rv) = r.get(k).filter(|rv| *rv != v) {
                all_conflicts.push((k, rv));
            }
        }
        if !all_conflicts.is_empty() {
            let total = all_conflicts.len();
            let mut previews: Vec<String> = all_conflicts
                .into_iter()
                .take(8)
                .map(|(k, rv)| {
                    let preview = rv
                        .as_str()
                        .map(|s| clean_text(s, 60))
                        .unwrap_or_else(|| clean_text(&rv.to_string(), 60));
                    format!("{}={preview}", clean_text(k, 32))
                })
                .collect();
            if total > 8 {
                previews.push(format!("(+{} more)", total - 8));
            }
            extras.push(format!("[args/rawInput conflict: {}]", previews.join(", ")));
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
        params: Value,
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
        let Ok(parsed) = serde_json::from_value::<PermissionParams>(params) else {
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
            if let Err(err) = self.cancel(out) {
                crate::log::line(&format!("acp: failed to queue session/cancel: {err}"));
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
    pub fn submit(
        &mut self,
        text: &str,
        image: Option<Zeroizing<String>>,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        if self.queued.is_some() || (self.next >= 4 && self.is_waiting()) {
            bail!("Turn already pending");
        }
        self.queued = Some((text.into(), image));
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
        let mut msg: Envelope = serde_json::from_slice(line).context("Invalid ACP message")?;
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
                    return self.handle_permission(id, msg.params, out, events);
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
                match msg.params.get_mut("update").map(Value::take) {
                    Some(update) => {
                        let kind = update.get("sessionUpdate").and_then(Value::as_str);
                        if kind == Some("tool_call_update") {
                            let status = update.get("status").and_then(Value::as_str).unwrap_or("");
                            if matches!(status, "failed" | "error") {
                                events.push(Event::ToolFailed);
                            }
                        } else if matches!(kind, Some("agent_message_chunk" | "tool_call")) {
                            let tool_info = if kind == Some("tool_call") {
                                tool_info_from_update(&update)
                            } else {
                                None
                            };
                            match serde_json::from_value::<Update>(update) {
                                Ok(Update::AgentMessageChunk {
                                    content: Content::Text { text },
                                }) => {
                                    self.saw_text = true;
                                    events.push(Event::Delta(text));
                                }
                                Ok(Update::ToolCall) => {
                                    events.push(Event::Tool);
                                    if let Some(info) = tool_info {
                                        events.push(Event::ToolInfo(info));
                                    }
                                }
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
mod tests;
