use super::{Event, PermissionRequest};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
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
    result: Option<Response>,
    error: Option<Error>,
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
    session_id: Option<String>,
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
fn clean_text(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    let mut count = 0;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            if count + 1 >= max {
                break;
            }
            out.push(' ');
            count += 1;
            pending_space = false;
        }
        if count >= max {
            break;
        }
        out.push(c);
        count += 1;
    }
    out
}
fn describe_tool(tool_call: &Value) -> (String, String) {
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
    let detail = match source {
        Some(s) => clean_text(s, 240),
        None => raw
            .as_object()
            .and_then(|o| o.values().find_map(Value::as_str))
            .map(|s| clean_text(s, 200))
            .unwrap_or_default(),
    };
    (title, detail)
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
#[derive(Default)]
pub(super) struct Protocol {
    images: bool,
    model: String,
    cwd: PathBuf,
    session: Option<String>,
    next: u64,
    queued: Option<(String, Option<Zeroizing<String>>)>,
    deadline: Option<Instant>,
    permission: Option<PendingPermission>,
    terminals: super::terminal::Terminals,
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
impl Protocol {
    pub fn start(
        model: &str,
        session: Option<&str>,
        cwd: PathBuf,
        out: &mut Vec<u8>,
    ) -> Result<Self> {
        write(
            out,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"terminal":true}}}),
        )?;
        Ok(Self {
            images: false,
            model: model.into(),
            session: session.map(str::to_owned),
            cwd,
            next: 1,
            deadline: Some(Instant::now() + Duration::from_secs(45)),
            queued: None,
            permission: None,
            terminals: Default::default(),
        })
    }
    fn write_cancelled_permission(out: &mut Vec<u8>, id: Value) -> Result<()> {
        write(
            out,
            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}}),
        )
    }
    pub fn respond_permission(&mut self, allow: bool, out: &mut Vec<u8>) -> Result<bool> {
        let Some(pending) = self.permission.take() else {
            return Ok(false);
        };
        if allow {
            write(
                out,
                json!({
                    "jsonrpc": "2.0",
                    "id": pending.id,
                    "result": {"outcome": {"outcome": "selected", "optionId": pending.allow}},
                }),
            )?;
        } else if let Some(option) = pending.deny {
            write(
                out,
                json!({
                    "jsonrpc": "2.0",
                    "id": pending.id,
                    "result": {"outcome": {"outcome": "selected", "optionId": option}},
                }),
            )?;
        } else {
            Self::write_cancelled_permission(out, pending.id)?;
        }
        Ok(true)
    }
    fn handle_permission(
        &mut self,
        id: Value,
        params: &Value,
        out: &mut Vec<u8>,
        events: &mut Vec<Event>,
    ) -> Result<()> {
        let Ok(parsed) = serde_json::from_value::<PermissionParams>(params.clone()) else {
            return Self::write_cancelled_permission(out, id);
        };
        if self.session.is_none()
            || parsed.session_id.as_deref() != self.session.as_deref()
            || self.permission.is_some()
        {
            return Self::write_cancelled_permission(out, id);
        }
        let Some(allow) = parsed
            .options
            .iter()
            .find(|o| o.kind.starts_with("allow") && !o.option_id.is_empty())
            .map(|o| o.option_id.clone())
        else {
            return Self::write_cancelled_permission(out, id);
        };
        let deny = parsed
            .options
            .iter()
            .find(|o| o.kind.starts_with("reject") && !o.option_id.is_empty())
            .map(|o| o.option_id.clone());
        let (title, detail) = describe_tool(&parsed.tool_call);
        self.permission = Some(PendingPermission { id, allow, deny });
        events.push(Event::Permission(PermissionRequest { title, detail }));
        Ok(())
    }
    pub fn has_active_terminals(&self) -> bool {
        self.terminals.has_active()
    }
    pub fn poll_terminals(&mut self, out: &mut Vec<u8>) -> Result<()> {
        for response in self.terminals.poll() {
            write(out, response)?;
        }
        Ok(())
    }
    fn handle_terminal(
        &mut self,
        method: &str,
        id: Value,
        params: &Value,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let reply = self.terminals.handle(
            method,
            id.clone(),
            params,
            self.session.as_deref(),
            &self.cwd,
        );
        match reply {
            Ok(Some(result)) => write(out, json!({"jsonrpc":"2.0","id":id,"result":result})),
            Ok(None) => Ok(()),
            Err(e) => write(
                out,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("{e:#}")}}),
            ),
        }
    }
    pub fn cancel(&self, out: &mut Vec<u8>) -> Result<bool> {
        if self.next < 4 || self.deadline.is_none() {
            return Ok(false);
        }
        write(
            out,
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId": self.session}}),
        )?;
        Ok(true)
    }
    pub fn timeout(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }
    pub fn submit(&mut self, text: &str, image: Option<String>, out: &mut Vec<u8>) -> Result<()> {
        if self.queued.is_some() || (self.next >= 4 && self.deadline.is_some()) {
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
            Self::write_cancelled_permission(out, pending.id)?;
        }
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
        self.deadline = Some(Instant::now() + Duration::from_secs(180));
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
                bail!("Mixed ACP request and response");
            }
            if let Some(id) = msg.id {
                if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)) {
                    bail!("Invalid ACP request ID");
                }
                if method.starts_with("terminal/") {
                    return self.handle_terminal(&method, id, &msg.params, out);
                }
                if method == "session/request_permission" {
                    return self.handle_permission(id, &msg.params, out, events);
                }
                // Never grant an interactive request without an explicit user decision.
                write(
                    out,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method"}}),
                )?;
                return Ok(());
            }
            if method == "session/update"
                && self.next >= 4
                && self.deadline.is_some()
                && msg.params["sessionId"].as_str() == self.session.as_deref()
            {
                match serde_json::from_value(msg.params["update"].clone())? {
                    Update::AgentMessageChunk {
                        content: Content::Text { text },
                    } => events.push(Event::Delta(text)),
                    Update::ToolCall => events.push(Event::Tool),
                    _ => {}
                }
            }
            return Ok(());
        }
        if self.deadline.is_none() || msg.id.and_then(|v| v.as_u64()) != Some(self.next) {
            bail!("Unsolicited ACP response");
        }
        if let Some(err) = msg.error {
            if msg.result.is_some() {
                bail!("Ambiguous ACP result");
            }
            self.deadline = None;
            self.permission = None;
            events.push(Event::Failed(err.message));
            return Ok(());
        }
        let result = msg.result.context("Missing ACP result")?;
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
                events.push(Event::Conversation(id.clone()));
                self.session = Some(id);
            }
            3 => self.deadline = None,
            _ => {
                self.deadline = None;
                self.permission = None;
                events.push(if result.stop_reason.as_deref() == Some("cancelled") {
                    Event::Cancelled
                } else if result.stop_reason.as_deref() == Some("end_turn") {
                    Event::Done
                } else {
                    Event::Failed(format!(
                        "AGY stopped: {}",
                        result.stop_reason.unwrap_or_default()
                    ))
                });
            }
        }
        self.next += 1;
        self.dispatch(out)
    }
}

#[test]
fn terminal_capability_and_deferred_wait() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    let init: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        init["params"]["clientCapabilities"],
        json!({"terminal": true})
    );
    out.clear();
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        p.receive(msg.as_bytes(), &mut out, &mut events).unwrap();
    }
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":10,"method":"terminal/create","params":{"sessionId":"s","command":"sh","args":["-c","printf hello"]}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    let id = reply["result"]["terminalId"].as_str().unwrap().to_owned();
    out.clear();
    let wait = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "terminal/wait_for_exit",
        "params": {"sessionId": "s", "terminalId": id},
    }))
    .unwrap();
    p.receive(&wait, &mut out, &mut events).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply: Value = loop {
        p.poll_terminals(&mut out).unwrap();
        if !out.is_empty() {
            break serde_json::from_slice(&out).unwrap();
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(reply["id"], 11);
    assert_eq!(reply["result"]["exitCode"], 0);
    out.clear();
    let output = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "terminal/output",
        "params": {"sessionId": "s", "terminalId": id},
    }))
    .unwrap();
    p.receive(&output, &mut out, &mut events).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["result"]["output"], "hello");
    assert_eq!(reply["result"]["truncated"], false);
    // Wrong session is rejected.
    out.clear();
    let wrong_session = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "terminal/release",
        "params": {"sessionId": "other", "terminalId": id},
    }))
    .unwrap();
    p.receive(&wrong_session, &mut out, &mut events).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["error"]["code"], -32602);
    // Release then the ID is invalid.
    out.clear();
    let release = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "terminal/release",
        "params": {"sessionId": "s", "terminalId": id},
    }))
    .unwrap();
    p.receive(&release, &mut out, &mut events).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["result"], json!({}));
    out.clear();
    p.receive(&output, &mut out, &mut events).unwrap();
    let reply: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(reply["error"]["code"], -32602);
}

#[test]
fn permission_request_roundtrip_and_rejections() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        p.receive(msg.as_bytes(), &mut out, &mut events).unwrap();
    }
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
    assert!(p.respond_permission(true, &mut out).unwrap());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "1");
    assert_eq!(v["result"]["outcome"]["outcome"], "selected");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    assert!(!p.respond_permission(true, &mut out).unwrap());
    // Explicit deny selects the reject option.
    events.clear();
    p.receive(&request("3", "df -h"), &mut out, &mut events)
        .unwrap();
    out.clear();
    assert!(p.respond_permission(false, &mut out).unwrap());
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
        })]
    );
    out.clear();
    assert!(p.respond_permission(false, &mut out).unwrap());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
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
