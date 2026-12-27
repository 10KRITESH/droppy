// A single AGY stream carries every turn until the island closes, the user
// changes model, or the process stops. Never resume an unrelated global chat.
use anyhow::{Context, Result, bail};
use rustix::fs::{MemfdFlags, OFlags, fcntl_setfl, memfd_create};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub fn command() -> Result<Command> {
    let home = std::env::var_os("HOME").context("Missing HOME")?;
    let mut cmd = Command::new(Path::new(&home).join(".local/bin/agy"));
    cmd.current_dir(Path::new(&home).join("personal_apps/island"))
        .env("NO_COLOR", "1");
    Ok(cmd)
}
fn configure(cmd: &mut Command, model: &str, conversation: Option<&str>) {
    // The variant already includes its effort. AGY rejects an extra --effort.
    cmd.args([
        "--agent",
        "island-chat",
        "--model",
        model,
        "--dangerously-skip-permissions",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--print-timeout",
        "180s",
    ]);
    if let Some(id) = conversation {
        cmd.args(["--conversation", id]);
    }
}

pub struct Job {
    child: Child,
    pub output: ChildStdout,
    pub input: ChildStdin,
    err: File,
    partial: Vec<u8>,
    unsent: Vec<u8>,
}
#[derive(Debug, PartialEq)]
pub enum Event {
    Conversation(String),
    Delta(String),
    Tool,
    Done(String),
    Failed(String),
    End(String),
}
fn parse(line: &[u8], events: &mut Vec<Event>) {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let kind = v["event"].as_str().unwrap_or_default();
    let data = if v[kind].is_object() { &v[kind] } else { &v };
    if matches!(kind, "init" | "result")
        && let Some(id) = v["conversation_id"]
            .as_str()
            .or_else(|| data["conversation_id"].as_str())
        && !id.is_empty()
        && id.len() < 256
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        events.push(Event::Conversation(id.to_owned()));
    }
    match kind {
        "step_update" if data["step_type"] == "agent_response" => {
            if let Some(delta) = data["text_delta"].as_str().filter(|s| !s.is_empty()) {
                events.push(Event::Delta(delta.to_owned()));
            }
        }
        "step_update" if data["step_type"] == "tool" => events.push(Event::Tool),
        "result" if data["status"] == "SUCCESS" => events.push(Event::Done(
            data["response"].as_str().unwrap_or("").to_owned(),
        )),
        "result" | "error" => {
            let reason = data["error"]
                .as_str()
                .or_else(|| data["message"].as_str())
                .or_else(|| v["error"].as_str())
                .unwrap_or("AGY could not complete this turn.");
            events.push(Event::Failed(reason.to_owned()));
        }
        _ => {}
    }
}
impl Job {
    pub fn start(model: &str, conversation: Option<&str>) -> Result<Self> {
        let mut cmd = command()?;
        configure(&mut cmd, model, conversation);
        Self::launch(cmd)
    }
    fn launch(mut cmd: Command) -> Result<Self> {
        let err = File::from(memfd_create("island-stderr", MemfdFlags::CLOEXEC)?);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err.try_clone()?)
            .spawn()
            .context("Could not launch AGY")?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let session = Self {
            child,
            input,
            output,
            err,
            partial: Vec::new(),
            unsent: Vec::new(),
        };
        fcntl_setfl(&session.output, OFlags::NONBLOCK)?;
        fcntl_setfl(&session.input, OFlags::NONBLOCK)?;
        Ok(session)
    }
    pub fn pending(&self) -> bool {
        !self.unsent.is_empty()
    }
    pub fn send(&mut self, prompt: &str) -> Result<()> {
        if self.pending() {
            bail!("Still sending the previous request")
        }
        self.unsent = serde_json::to_vec(&json!({"event":"user","message":{"content":prompt}}))?;
        self.unsent.push(b'\n');
        self.flush()
    }
    fn flush(&mut self) -> Result<()> {
        while self.pending() {
            match self.input.write(&self.unsent) {
                Ok(0) => bail!("AGY input closed"),
                Ok(n) => {
                    self.unsent.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    pub fn read(&mut self) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let mut buf = [0; 16384];
        // Bound work per dispatch so a burst of tool output cannot starve Wayland.
        for _ in 0..16 {
            match self.output.read(&mut buf) {
                Ok(0) => {
                    if !self.partial.is_empty() {
                        parse(&self.partial, &mut events);
                    }
                    self.err.rewind()?;
                    let mut bytes = Vec::new();
                    (&mut self.err).take(4096).read_to_end(&mut bytes)?;
                    let reason = String::from_utf8_lossy(&bytes).trim().to_owned();
                    events.push(Event::End(if reason.is_empty() {
                        "AGY closed before replying.".into()
                    } else {
                        reason
                    }));
                    return Ok(events);
                }
                Ok(n) => {
                    for part in buf[..n].split_inclusive(|c| *c == b'\n') {
                        self.partial.extend_from_slice(part);
                        if self.partial.len() > 4 * 1024 * 1024 {
                            bail!("Oversized AGY event")
                        }
                        if part.ends_with(b"\n") {
                            parse(&self.partial, &mut events);
                            self.partial.clear();
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        self.flush()?;
        Ok(events)
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments() {
        let mut cmd = Command::new("agy");
        configure(&mut cmd, "gemini-helium-low", Some("island-session"));
        let args: Vec<_> = cmd.get_args().map(|v| v.to_str().unwrap()).collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--conversation", "island-session"])
        );
        assert!(args.windows(2).any(|w| w == ["--agent", "island-chat"]));
        assert!(!args.contains(&"--effort") && !args.contains(&"-p"));
    }
    #[test]
    fn events() {
        let mut events = vec![];
        for line in [
            r#"{"event":"init","conversation_id":"abc"}"#,
            r#"{"event":"step_update","step_update":{"step_type":"thinking","text_delta":"private"}}"#,
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"Hi"}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Hi!"}}"#,
        ] {
            parse(line.as_bytes(), &mut events);
        }
        assert_eq!(
            events,
            vec![
                Event::Conversation("abc".into()),
                Event::Delta("Hi".into()),
                Event::Done("Hi!".into())
            ]
        );
    }
    #[test]
    fn two_turns_one_process() {
        let mut mock = Command::new("/usr/bin/awk");
        mock.args(["-W","interactive",r#"{ print "{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"" NR "\"}}"; fflush() }"#]);
        let mut job = Job::launch(mock).unwrap();
        let id = job.child.id();
        for i in 1..=2 {
            job.send("line 1\nline 2").unwrap();
            let mut events = vec![];
            for _ in 0..100 {
                events.extend(job.read().unwrap());
                if !events.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(events, vec![Event::Done(i.to_string())]);
            assert_eq!(job.child.id(), id);
        }
    }
}
