use super::Event;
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
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}),
        )?;
        Ok(Self {
            images: false,
            model: model.into(),
            session: session.map(str::to_owned),
            cwd,
            next: 1,
            deadline: Some(Instant::now() + Duration::from_secs(45)),
            queued: None,
        })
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
                // Never grant an interactive request on behalf of the user.
                let response = if method == "session/request_permission" {
                    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
                } else {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client method"}})
                };
                return write(out, response);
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
    // Inbound permission request is always cancelled; unknown method gets -32601.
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
