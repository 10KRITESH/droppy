use anyhow::{Result, bail};
use rustix::{
    fs::{OFlags, fcntl_setfl},
    process::{Pid, Signal, kill_process_group},
};
use serde_json::json;
use std::{
    fs,
    io::{self, Read},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::PathBuf,
    process::{Child, ChildStderr, ChildStdout, Stdio},
    time::{Duration, Instant},
};

pub const VISIBLE: usize = 6;
const MAX_ID_LEN: usize = 128;
const MAX_CATALOG_BYTES: usize = 256 * 1024;
const MAX_ERR_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub family: String,
    pub effort: String,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            id: "Gemini Helium (Low)".into(),
            family: "Gemini Helium".into(),
            effort: "Low".into(),
        }
    }
}
impl Choice {
    pub fn title(&self) -> &str {
        self.family.strip_prefix("Gemini ").unwrap_or(&self.family)
    }
}

pub fn validate_id(id: &str) -> bool {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || id.starts_with('-')
        || id.starts_with('/')
        || id.ends_with('/')
        || id.contains("..")
        || id.contains("//")
    {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._- /()".contains(c))
        && !id.chars().any(|c| c.is_control())
}

fn validate_catalog_id(id: &str) -> bool {
    id.contains('-') && !id.contains([' ', '(', ')']) && validate_id(id)
}

fn location() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state/handy/model.json"))
}
fn saved() -> Option<Choice> {
    let val: serde_json::Value = serde_json::from_slice(&fs::read(location()?).ok()?).ok()?;
    let id = val["id"].as_str()?;
    let family = val["family"].as_str()?;
    let effort = val["effort"].as_str()?;
    if !validate_id(id) || family.trim().is_empty() || family.len() > 128 || effort.len() > 64 {
        return None;
    }
    if id.chars().any(char::is_control)
        || family.chars().any(char::is_control)
        || effort.chars().any(char::is_control)
    {
        return None;
    }
    Some(Choice {
        id: id.into(),
        family: family.into(),
        effort: effort.into(),
    })
}
fn save(choice: &Choice) {
    if !validate_id(&choice.id) {
        return;
    }
    if let Some(path) = location()
        && let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let payload =
            json!({"id":choice.id,"family":choice.family,"effort":choice.effort}).to_string();
        let opened = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(OFlags::NOFOLLOW.bits() as i32)
            .open(&tmp);
        if let Ok(mut f) = opened {
            use std::io::Write;
            if f.write_all(payload.as_bytes()).is_ok() && f.sync_all().is_ok() {
                drop(f);
                if fs::rename(&tmp, path).is_err() {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                drop(f);
                let _ = fs::remove_file(&tmp);
            }
        }
    }
}

pub type Catalog = Vec<Vec<Choice>>;
pub fn parse(text: &str) -> Catalog {
    let mut groups: Catalog = vec![];
    let levels = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    for line in text.lines() {
        let mut trimmed = line.trim();
        for prefix in ["* ", "• ", "- ", "> "] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                trimmed = rest.trim_start();
                break;
            }
        }
        let mut fields = trimmed.split_whitespace();
        let Some(id) = fields.next() else { continue };
        if !validate_catalog_id(id) {
            continue;
        }
        let display = fields.collect::<Vec<_>>().join(" ");
        let display = display
            .trim_start_matches(['|', ' '])
            .trim_end_matches(" (default)")
            .trim_end_matches(" (current)");
        let label = if display.is_empty() { id } else { display };
        let suffix = id.rsplit('-').next().unwrap_or("");
        let paren = label.strip_suffix(')').and_then(|s| s.rsplit_once(" ("));
        let level = paren
            .map(|(_, s)| s)
            .filter(|s| levels.contains(&s.to_lowercase().as_str()))
            .unwrap_or(suffix)
            .to_lowercase();
        let (family, effort) = if levels.contains(&level.as_str()) {
            let mut family = paren.map_or(label, |(base, _)| base).to_owned();
            for sep in ["-", " "] {
                let ending = format!("{sep}{level}");
                if family.len() >= ending.len()
                    && family.is_char_boundary(family.len() - ending.len())
                    && family[family.len() - ending.len()..].eq_ignore_ascii_case(&ending)
                {
                    family.truncate(family.len() - ending.len());
                }
            }
            let mut name = level;
            name[..1].make_ascii_uppercase();
            (family, name)
        } else {
            (label.to_owned(), String::new())
        };
        if family.is_empty() {
            continue;
        }
        let item = Choice {
            id: id.to_owned(),
            family,
            effort,
        };
        if let Some(group) = groups.iter_mut().find(|g| g[0].family == item.family) {
            if !group.iter().any(|v| v.id == id) {
                group.push(item)
            }
        } else {
            groups.push(vec![item])
        }
    }
    for g in &mut groups {
        g.sort_by_key(|c| {
            levels
                .iter()
                .position(|l| l.eq_ignore_ascii_case(&c.effort))
        })
    }
    groups
}
pub struct Discovery {
    child: Child,
    out: Option<ChildStdout>,
    err: Option<ChildStderr>,
    data: Vec<u8>,
    stderr: Vec<u8>,
    start: Instant,
}
fn drain_bounded(pipe: &mut Option<impl Read>, buf: &mut Vec<u8>, limit: usize, keep_tail: bool) {
    let Some(reader) = pipe.as_mut() else {
        return;
    };
    let mut chunk = [0u8; 4096];
    for _ in 0..8 {
        match reader.read(&mut chunk) {
            Ok(0) => {
                *pipe = None;
                break;
            }
            Ok(n) => {
                if keep_tail {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > limit {
                        let drop_n = buf.len() - limit;
                        buf.drain(..drop_n);
                    }
                } else if buf.len() < limit {
                    let take = (limit - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(_) => {
                *pipe = None;
                break;
            }
        }
    }
}
impl Discovery {
    pub fn start() -> Result<Self> {
        let mut child = crate::agy::command()?
            .arg("models")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let out = child.stdout.take();
        let err = child.stderr.take();
        if let Some(ref o) = out {
            let _ = fcntl_setfl(o, OFlags::NONBLOCK);
        }
        if let Some(ref e) = err {
            let _ = fcntl_setfl(e, OFlags::NONBLOCK);
        }
        Ok(Self {
            child,
            out,
            err,
            data: Vec::new(),
            stderr: Vec::new(),
            start: Instant::now(),
        })
    }
    pub fn check(&mut self) -> Result<Option<Catalog>> {
        drain_bounded(&mut self.out, &mut self.data, MAX_CATALOG_BYTES, false);
        drain_bounded(&mut self.err, &mut self.stderr, MAX_ERR_BYTES, true);
        if self.start.elapsed() > Duration::from_secs(20) {
            bail!("Model lookup timed out")
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        drain_bounded(&mut self.out, &mut self.data, MAX_CATALOG_BYTES, false);
        drain_bounded(&mut self.err, &mut self.stderr, MAX_ERR_BYTES, true);
        if !status.success() {
            let msg = String::from_utf8_lossy(&self.stderr).trim().to_owned();
            if msg.is_empty() {
                bail!("Model lookup failed");
            }
            bail!("Model lookup failed: {msg}");
        }
        let text = String::from_utf8_lossy(&self.data);
        let catalog = parse(&text);
        if catalog.is_empty() {
            bail!("No available models")
        }
        Ok(Some(catalog))
    }
}
impl Drop for Discovery {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            if let Some(pid) = Pid::from_raw(self.child.id() as i32) {
                let _ = kill_process_group(pid, Signal::TERM);
                for _ in 0..10 {
                    if !matches!(self.child.try_wait(), Ok(None)) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = kill_process_group(pid, Signal::KILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Default)]
pub struct Picker {
    pub active: Choice,
    pub groups: Catalog,
    pub open: bool,
    pub failed: bool,
    pub family: usize,
    pub level: usize,
    pub first: usize,
    pub right: bool,
}
impl Picker {
    pub fn load() -> Self {
        Self {
            active: saved().unwrap_or_default(),
            ..Self::default()
        }
    }
    pub fn align(&mut self) {
        self.family = self
            .groups
            .iter()
            .position(|g| {
                g.iter()
                    .any(|v| v.id == self.active.id || v.family == self.active.family)
            })
            .unwrap_or(0);
        self.first = self
            .family
            .saturating_sub(2)
            .min(self.groups.len().saturating_sub(VISIBLE));
        self.select(self.family);
    }
    pub fn select(&mut self, i: usize) {
        if let Some(g) = self.groups.get(i) {
            self.family = i;
            self.level = g
                .iter()
                .position(|v| v.effort == self.active.effort)
                .unwrap_or(0);
            self.first = self.first.min(i).max((i + 1).saturating_sub(VISIBLE));
        }
    }
    pub fn step(&mut self, delta: isize) {
        if self.groups.is_empty() {
            return;
        }
        if self.right {
            if let Some(group) = self.groups.get(self.family)
                && !group.is_empty()
            {
                self.level = self.level.saturating_add_signed(delta).min(group.len() - 1);
            }
        } else {
            self.select(
                self.family
                    .saturating_add_signed(delta)
                    .min(self.groups.len() - 1),
            );
        }
    }
    pub fn commit(&mut self, i: usize) -> bool {
        let Some(choice) = self.groups.get(self.family).and_then(|g| g.get(i)) else {
            return false;
        };
        self.open = false;
        if self.active == *choice {
            return false;
        }
        self.active = choice.clone();
        save(&self.active);
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_variant_ids() {
        let c = parse(
            "Available models:\ngemini-helium-high   Gemini Helium (High)\ngemini-helium-low  Gemini Helium (Low)\nother-fixed   Other (Thinking)\n",
        );
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0][0],
            Choice {
                family: "Gemini Helium".into(),
                effort: "Low".into(),
                id: "gemini-helium-low".into()
            }
        );
        assert_eq!(c[1][0].effort, "");
    }
    #[test]
    fn rejects_invalid_ids_and_safe_step() {
        assert!(!validate_id(""));
        assert!(!validate_id("--dangerously-skip-permissions"));
        assert!(!validate_id("-flag"));
        assert!(!validate_id("../escape"));
        assert!(!validate_id("/leading-slash"));
        assert!(!validate_id("trailing-slash/"));
        assert!(!validate_id("double//slash"));
        assert!(validate_id("gemini-helium-low"));
        assert!(validate_id("Gemini Helium (Low)"));
        assert!(validate_id("google/gemini-2.5-flash"));
        let parsed = parse("--evil-flag Evil\n../bad Bad\nok-low Ok (Low)\n");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0][0].id, "ok-low");
        let mut p = Picker {
            groups: parsed,
            family: 99,
            right: true,
            ..Default::default()
        };
        p.step(1);
    }
}
