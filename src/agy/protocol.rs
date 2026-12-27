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
    session_id: Option<String>,
    stop_reason: Option<String>,
}
#[derive(Deserialize)]
struct Error {
    message: String,
}
#[derive(Deserialize)]
struct Envelope {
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
    model: String,
    cwd: PathBuf,
    session: Option<String>,
    next: u64,
    queued: Option<(String, Option<Zeroizing<String>>)>,
    deadline: Option<Instant>,
}
fn write(out: &mut Vec<u8>, v: impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *out, &v)?;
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
            model: model.into(),
            session: session.map(str::to_owned),
            cwd,
            next: 1,
            deadline: Some(Instant::now() + Duration::from_secs(45)),
            queued: None,
        })
    }
    pub fn timeout(&self) -> Option<Duration> {
        self.deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }
    pub fn submit(&mut self, text: &str, image: Option<&str>, out: &mut Vec<u8>) -> Result<()> {
        if self.queued.is_some() || (self.next >= 4 && self.deadline.is_some()) {
            bail!("Turn already pending");
        }
        self.queued = Some((text.into(), image.map(|s| Zeroizing::new(s.to_owned()))));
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
        if let Some(method) = msg.method {
            if let Some(id) = msg.id {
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
        if msg.id.and_then(|v| v.as_u64()) != Some(self.next) {
            return Ok(());
        }
        if let Some(err) = msg.error {
            events.push(Event::Failed(err.message));
            return Ok(());
        }
        let result = msg.result.context("Missing ACP result")?;
        match self.next {
            1 => {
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
                events.push(if result.stop_reason.as_deref() == Some("end_turn") {
                    Event::Done(String::new())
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
    p.submit("hello", Some("YWJj"), &mut out).unwrap();
    for msg in [
        r#"{"id":1,"result":{}}"#,
        r#"{"id":2,"result":{"sessionId":"s"}}"#,
        r#"{"id":3,"result":{}}"#,
    ] {
        out.clear();
        p.receive(msg.as_bytes(), &mut out, &mut events).unwrap();
    }
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v["params"]["prompt"][1],
        json!({"type":"image","mimeType":"image/jpeg","data":"YWJj"})
    );
    p.receive(br#"{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"a\n\"\\\t\u2603"}}}}"#,&mut out,&mut events).unwrap();
    p.receive(
        br#"{"id":4,"result":{"stopReason":"end_turn"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Conversation("s".into()),
            Event::Delta("a\n\"\\\t☃".into()),
            Event::Done(String::new())
        ]
    );
    out.clear();
    p.submit("next", None, &mut out).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&out).unwrap()["id"], 5);
}
