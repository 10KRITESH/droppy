use anyhow::{Result, bail};
use rustix::fs::{OFlags, fcntl_setfl};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::process::CommandExt,
    process::{Child, ChildStderr, ChildStdout, Stdio},
    time::{Duration, Instant},
};

pub const VISIBLE: usize = 6;
const MAX_ID_LEN: usize = 128;
const MAX_CATALOG_BYTES: usize = 256 * 1024;
const MAX_ERR_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub family: String,
    pub effort: String,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            id: "gemini-helium-low".into(),
            family: "Gemini Helium".into(),
            effort: "Low".into(),
        }
    }
}
impl Choice {
    fn valid(&self) -> bool {
        validate_id(&self.id)
            && !self.family.trim().is_empty()
            && self.family.len() <= 128
            && self.effort.len() <= 64
            && !self
                .family
                .chars()
                .chain(self.effort.chars())
                .any(char::is_control)
    }
    pub fn persist(self) -> std::io::Result<crate::worker::Worker<bool>> {
        crate::worker::Worker::spawn("dropy-model-save", move || {
            location().is_some_and(|path| save(&path, &self).is_ok())
        })
    }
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
        .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        && !id.chars().any(|c| c.is_control())
}

fn validate_catalog_id(id: &str) -> bool {
    validate_id(id)
        && !matches!(
            id.to_ascii_lowercase().as_str(),
            "available" | "models" | "model" | "id" | "name"
        )
}

mod storage;
use storage::{location, save, saved};
pub type Catalog = Vec<Vec<Choice>>;
pub fn parse(text: &str) -> Catalog {
    let mut groups: Catalog = vec![];
    let mut ids = std::collections::HashSet::new();
    let mut families = std::collections::HashMap::new();
    let levels = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    for line in text.lines() {
        if ids.len() >= 1024 {
            break;
        }
        if line.len() > 512 {
            continue;
        }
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
            for sep in [" - ", "-", " "] {
                let ending = format!("{sep}{level}");
                if family.len() >= ending.len()
                    && family.is_char_boundary(family.len() - ending.len())
                    && family[family.len() - ending.len()..].eq_ignore_ascii_case(&ending)
                {
                    family.truncate(family.len() - ending.len());
                    break;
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
        if !item.valid() || !ids.insert(id) {
            continue;
        }
        let idx = *families.entry(item.family.clone()).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[idx].push(item);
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
    child: Option<Child>,
    exit_status: Option<std::process::ExitStatus>,
    pub out: Option<ChildStdout>,
    pub err: Option<ChildStderr>,
    data: Vec<u8>,
    stderr: Vec<u8>,
    start: Instant,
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
        if out
            .as_ref()
            .is_none_or(|o| fcntl_setfl(o, OFlags::NONBLOCK).is_err())
            || err
                .as_ref()
                .is_none_or(|e| fcntl_setfl(e, OFlags::NONBLOCK).is_err())
        {
            crate::agy::terminate_group(child, false);
            bail!("Could not configure model discovery pipes");
        }
        Ok(Self {
            child: Some(child),
            exit_status: None,
            out,
            err,
            data: Vec::new(),
            stderr: Vec::new(),
            start: Instant::now(),
        })
    }
    pub fn check(&mut self) -> Result<Option<Catalog>> {
        crate::agy::drain_pipe(&mut self.out, &mut self.data, MAX_CATALOG_BYTES + 1, false);
        crate::agy::drain_pipe(&mut self.err, &mut self.stderr, MAX_ERR_BYTES, true);
        if self.start.elapsed() > Duration::from_secs(20) {
            bail!("Model lookup timed out")
        }
        if self.exit_status.is_none() {
            let Some(child) = self.child.as_mut() else {
                return Ok(None);
            };
            let Some(status) = child.try_wait()? else {
                return Ok(None);
            };
            // Clear immediately after reaping so Drop/timeout never signals a reused PID.
            self.child = None;
            self.exit_status = Some(status);
        }
        if self.out.is_some() {
            return Ok(None);
        }
        let status = self.exit_status.expect("set above");
        if self.data.len() > MAX_CATALOG_BYTES {
            bail!("Model catalog too large");
        }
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
        if let Some(child) = self.child.take() {
            crate::agy::terminate_group(child, false);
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
    pub fn first_level(&self) -> usize {
        (self.level + 1).saturating_sub(VISIBLE)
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
        if !choice.valid() || self.active == *choice {
            return false;
        }
        self.active = choice.clone();
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_and_paging() {
        assert_eq!(Choice::default().id, "gemini-helium-low");
        let groups = parse("o3  Reasoner\nfoo-low  Foo - Low\nfoo-high  Foo - High");
        assert_eq!(groups[0][0].id, "o3");
        assert_eq!(groups[1][0].family, "Foo");
        assert_eq!(groups[1].len(), 2);
        let mut p = Picker {
            groups: vec![vec![Choice::default(); 8]],
            right: true,
            ..Default::default()
        };
        p.step(7);
        assert_eq!(p.first_level(), 2);
        p.step(-7);
        assert_eq!(p.first_level(), 0);
    }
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
        assert!(!validate_id("Gemini Helium (Low)"));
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
