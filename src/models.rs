use anyhow::{Result, bail};
use rustix::fs::{MemfdFlags, memfd_create};
use serde_json::json;
use std::{
    fs,
    io::{Read, Seek},
    path::PathBuf,
    process::{Child, Stdio},
    time::{Duration, Instant},
};

pub const VISIBLE: usize = 6;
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
fn location() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state/island/model.json"))
}
fn saved() -> Option<Choice> {
    let val: serde_json::Value = serde_json::from_slice(&fs::read(location()?).ok()?).ok()?;
    Some(Choice {
        id: val["id"].as_str()?.into(),
        family: val["family"].as_str()?.into(),
        effort: val["effort"].as_str()?.into(),
    })
}
fn save(choice: &Choice) {
    if let Some(path) = location()
        && let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let tmp = path.with_extension("tmp");
        if fs::write(
            &tmp,
            json!({"id":choice.id,"family":choice.family,"effort":choice.effort}).to_string(),
        )
        .is_ok()
        {
            let _ = fs::rename(tmp, path);
        }
    }
}

pub type Catalog = Vec<Vec<Choice>>;
pub fn parse(text: &str) -> Catalog {
    let mut groups: Catalog = vec![];
    let levels = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    for line in text.lines() {
        let mut fields = line
            .trim()
            .trim_start_matches(['*', '•', '-', '>', ' '])
            .split_whitespace();
        let Some(id) = fields.next() else { continue };
        if !id.contains('-')
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        {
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
                if family.to_lowercase().ends_with(&ending) {
                    family.truncate(family.len() - ending.len())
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
    out: fs::File,
    start: Instant,
}
impl Discovery {
    pub fn start() -> Result<Self> {
        let out = fs::File::from(memfd_create("island-models", MemfdFlags::CLOEXEC)?);
        let child = crate::agy::command()?
            .arg("models")
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            child,
            out,
            start: Instant::now(),
        })
    }
    pub fn check(&mut self) -> Result<Option<Catalog>> {
        if self.start.elapsed() > Duration::from_secs(20) {
            bail!("Model lookup timed out")
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        if !status.success() {
            bail!("Model lookup failed")
        }
        self.out.rewind()?;
        let mut data = String::new();
        (&mut self.out).take(256 * 1024).read_to_string(&mut data)?;
        let catalog = parse(&data);
        if catalog.is_empty() {
            bail!("No available models")
        }
        Ok(Some(catalog))
    }
}
impl Drop for Discovery {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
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
            self.level = self
                .level
                .saturating_add_signed(delta)
                .min(self.groups[self.family].len() - 1)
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
}
