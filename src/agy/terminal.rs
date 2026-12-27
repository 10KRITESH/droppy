//! ACP client-side terminal capability: process lifecycle, bounded output and
//! deferred `terminal/wait_for_exit` responses driven by the Wayland loop.
use anyhow::{Result, anyhow, bail};
use rustix::{
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Read},
    os::unix::process::{CommandExt, ExitStatusExt},
    path::Path,
    process::{Child, ChildStderr, ChildStdout, Stdio},
};
use zeroize::Zeroize;

const DEFAULT_OUTPUT_LIMIT: usize = 1024 * 1024;
const MAX_OUTPUT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Terminals {
    map: HashMap<String, Terminal>,
    next: u64,
}

struct Terminal {
    child: Option<Child>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    output: Vec<u8>,
    truncated: bool,
    limit: usize,
    exit: Option<Exit>,
    waiting: Vec<Value>,
}

#[derive(Clone, Copy)]
struct Exit {
    code: Option<u32>,
    signal: Option<i32>,
}

impl Exit {
    fn from_status(status: std::process::ExitStatus) -> Self {
        Self {
            code: status.code().map(|code| code as u32),
            signal: status.signal(),
        }
    }
    fn json(self) -> Value {
        json!({
            "exitCode": self.code,
            "signal": self.signal.map(signal_name),
        })
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.output.zeroize();
        if let Some(child) = self.child.take() {
            crate::agy::terminate_group(child, false);
        }
    }
}

impl Terminal {
    fn update(&mut self) {
        drain(
            &mut self.stdout,
            &mut self.output,
            self.limit,
            &mut self.truncated,
        );
        drain(
            &mut self.stderr,
            &mut self.output,
            self.limit,
            &mut self.truncated,
        );
        if self.exit.is_none() {
            let waited = self.child.as_mut().map(Child::try_wait);
            match waited {
                Some(Ok(Some(status))) => {
                    self.exit = Some(Exit::from_status(status));
                    self.child = None;
                }
                Some(Err(_)) => {
                    self.exit = Some(Exit {
                        code: None,
                        signal: None,
                    });
                    self.child = None;
                }
                _ => {}
            }
        }
        if self.exit.is_some() {
            drain(
                &mut self.stdout,
                &mut self.output,
                self.limit,
                &mut self.truncated,
            );
            drain(
                &mut self.stderr,
                &mut self.output,
                self.limit,
                &mut self.truncated,
            );
        }
    }

    fn kill(&mut self) {
        self.update();
        if self.exit.is_none() {
            if let Some(child) = self.child.as_ref()
                && let Some(group) = Pid::from_raw(child.id() as i32)
            {
                let _ = kill_process_group(group, Signal::KILL);
            }
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

impl Terminals {
    pub(super) fn has_active(&self) -> bool {
        self.map
            .values()
            .any(|terminal| terminal.exit.is_none() || !terminal.waiting.is_empty())
    }

    pub(super) fn poll(&mut self) -> Vec<Value> {
        let mut responses = Vec::new();
        for terminal in self.map.values_mut() {
            terminal.update();
            if let Some(exit) = terminal.exit
                && !terminal.waiting.is_empty()
            {
                let result = exit.json();
                for id in terminal.waiting.drain(..) {
                    responses.push(json!({"jsonrpc":"2.0","id":id,"result":result.clone()}));
                }
            }
        }
        responses
    }

    /// Returns the immediate JSON-RPC result, or `None` when the response is
    /// deferred until the command exits.
    pub(super) fn handle(
        &mut self,
        method: &str,
        id: Value,
        params: &Value,
        session: Option<&str>,
        default_cwd: &Path,
    ) -> Result<Option<Value>> {
        let requested_session = params.get("sessionId").and_then(Value::as_str);
        if session.is_none() || requested_session != session {
            bail!("Invalid terminal session");
        }
        match method {
            "terminal/create" => {
                let id = self.create(params, default_cwd)?;
                Ok(Some(json!({"terminalId": id})))
            }
            "terminal/output" => {
                let terminal = self.terminal(params)?;
                terminal.update();
                let output = String::from_utf8_lossy(&terminal.output).into_owned();
                let mut result = json!({
                    "output": output,
                    "truncated": terminal.truncated,
                });
                if let Some(exit) = terminal.exit {
                    result["exitStatus"] = exit.json();
                }
                Ok(Some(result))
            }
            "terminal/wait_for_exit" => {
                let terminal = self.terminal(params)?;
                terminal.update();
                if let Some(exit) = terminal.exit {
                    Ok(Some(exit.json()))
                } else {
                    terminal.waiting.push(id);
                    Ok(None)
                }
            }
            "terminal/kill" => {
                self.terminal(params)?.kill();
                Ok(Some(json!({})))
            }
            "terminal/release" => {
                let id = terminal_id(params)?;
                if self.map.remove(&id).is_none() {
                    bail!("Unknown terminal ID");
                }
                Ok(Some(json!({})))
            }
            _ => bail!("Unsupported terminal method"),
        }
    }

    fn terminal(&mut self, params: &Value) -> Result<&mut Terminal> {
        let id = terminal_id(params)?;
        self.map.get_mut(&id).ok_or(anyhow!("Unknown terminal ID"))
    }

    fn create(&mut self, params: &Value, default_cwd: &Path) -> Result<String> {
        let command = params
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.is_empty())
            .ok_or_else(|| anyhow!("Missing terminal command"))?;
        let mut cmd = crate::agy::terminal_command(command);
        if let Some(args) = params.get("args") {
            let args = args
                .as_array()
                .ok_or_else(|| anyhow!("Invalid terminal arguments"))?;
            for arg in args {
                cmd.arg(
                    arg.as_str()
                        .ok_or_else(|| anyhow!("Invalid terminal argument"))?,
                );
            }
        }
        if let Some(env) = params.get("env") {
            let env = env
                .as_array()
                .ok_or_else(|| anyhow!("Invalid terminal environment"))?;
            for entry in env {
                let name = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty() && !name.contains('=') && !name.contains('\0'))
                    .ok_or_else(|| anyhow!("Invalid terminal environment variable"))?;
                let value = entry
                    .get("value")
                    .and_then(Value::as_str)
                    .filter(|value| !value.contains('\0'))
                    .ok_or_else(|| anyhow!("Invalid terminal environment value"))?;
                cmd.env(name, value);
            }
        }
        let cwd = match params.get("cwd").and_then(Value::as_str) {
            Some(cwd) => {
                let path = Path::new(cwd);
                if !path.is_absolute() {
                    bail!("Terminal working directory must be absolute");
                }
                path.to_path_buf()
            }
            None => default_cwd.to_path_buf(),
        };
        let limit = params
            .get("outputByteLimit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_OUTPUT_LIMIT, |limit| {
                usize::try_from(limit)
                    .unwrap_or(MAX_OUTPUT_LIMIT)
                    .min(MAX_OUTPUT_LIMIT)
            });
        cmd.current_dir(cwd)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(pipe) = &stdout
            && let Err(e) = fcntl_setfl(pipe, OFlags::NONBLOCK)
        {
            crate::agy::terminate_group(child, false);
            return Err(e.into());
        }
        if let Some(pipe) = &stderr
            && let Err(e) = fcntl_setfl(pipe, OFlags::NONBLOCK)
        {
            crate::agy::terminate_group(child, false);
            return Err(e.into());
        }
        self.next = self.next.saturating_add(1).max(1);
        let id = format!("term-{}", self.next);
        self.map.insert(
            id.clone(),
            Terminal {
                child: Some(child),
                stdout,
                stderr,
                output: Vec::new(),
                truncated: false,
                limit,
                exit: None,
                waiting: Vec::new(),
            },
        );
        Ok(id)
    }
}

fn terminal_id(params: &Value) -> Result<String> {
    params
        .get("terminalId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("Invalid terminal ID"))
}

fn drain(pipe: &mut Option<impl Read>, output: &mut Vec<u8>, limit: usize, truncated: &mut bool) {
    let mut buf = [0u8; 8192];
    let mut eof = false;
    if let Some(reader) = pipe.as_mut() {
        for _ in 0..16 {
            match reader.read(&mut buf) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => push_output(output, &buf[..n], limit, truncated),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
    }
    if eof {
        *pipe = None;
    }
}

fn push_output(output: &mut Vec<u8>, chunk: &[u8], limit: usize, truncated: &mut bool) {
    if limit == 0 {
        if !chunk.is_empty() {
            *truncated = true;
        }
        return;
    }
    output.extend_from_slice(chunk);
    if output.len() <= limit {
        return;
    }
    let mut start = output.len() - limit;
    while start < output.len() && (output[start] & 0xC0) == 0x80 {
        start += 1;
    }
    output.drain(..start);
    *truncated = true;
}

fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        7 => "SIGBUS",
        8 => "SIGFPE",
        9 => "SIGKILL",
        10 => "SIGUSR1",
        11 => "SIGSEGV",
        12 => "SIGUSR2",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => return format!("SIG{signal}"),
    };
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kill_resolves_deferred_wait_and_release_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut terminals = Terminals::default();
        let create = json!({"sessionId":"s","command":"sleep","args":["30"]});
        let reply = terminals
            .handle("terminal/create", json!(1), &create, Some("s"), dir.path())
            .unwrap()
            .unwrap();
        let id = reply["terminalId"].as_str().unwrap().to_owned();
        let wait = json!({"sessionId":"s","terminalId":id});
        assert!(
            terminals
                .handle(
                    "terminal/wait_for_exit",
                    json!(2),
                    &wait,
                    Some("s"),
                    dir.path()
                )
                .unwrap()
                .is_none()
        );
        let kill = json!({"sessionId":"s","terminalId":id});
        terminals
            .handle("terminal/kill", json!(3), &kill, Some("s"), dir.path())
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let reply = loop {
            let responses = terminals.poll();
            if let Some(reply) = responses.into_iter().next() {
                break reply;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(reply["id"], 2);
        assert_eq!(reply["result"]["signal"], "SIGKILL");
        terminals
            .handle("terminal/release", json!(4), &kill, Some("s"), dir.path())
            .unwrap();
    }

    #[test]
    fn truncation_stays_on_utf8_boundaries() {
        let mut out = Vec::new();
        let mut truncated = false;
        push_output(&mut out, "a界".as_bytes(), 3, &mut truncated);
        assert!(truncated);
        assert_eq!(std::str::from_utf8(&out).unwrap(), "界");
        let mut out = Vec::new();
        let mut truncated = false;
        push_output(&mut out, "😀".as_bytes(), 3, &mut truncated);
        assert!(truncated && out.is_empty());
        let mut out = Vec::new();
        let mut truncated = false;
        push_output(&mut out, b"abcd", 0, &mut truncated);
        assert!(truncated && out.is_empty());
    }
}
