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
#[serde(deny_unknown_fields)]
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
                .any(|c| c.is_control() || crate::config::has_bidi_control(c))
    }
    pub fn persist(self) -> std::io::Result<crate::worker::Worker<bool>> {
        crate::worker::Worker::spawn("droppy-model-save", move || {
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
use storage::{cache_location, load_catalog, location, save, save_catalog, saved};
pub type Catalog = Vec<Vec<Choice>>;

pub fn persist_catalog(groups: Catalog) -> std::io::Result<crate::worker::Worker<bool>> {
    crate::worker::Worker::spawn("droppy-model-cache-save", move || {
        cache_location().is_some_and(|path| save_catalog(&path, &groups).is_ok())
    })
}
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
        let effort_paren = paren.filter(|(_, s)| levels.contains(&s.to_lowercase().as_str()));
        let level = effort_paren.map_or(suffix, |(_, s)| s).to_lowercase();
        let (family, effort) = if levels.contains(&level.as_str()) {
            let mut family = effort_paren.map_or(label, |(base, _)| base).to_owned();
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
pub fn pi_display_name(model: &str) -> String {
    let name = model.strip_prefix("droppy-").unwrap_or(model);
    if let Some((base, tag)) = name.rsplit_once(':')
        && let Some(num) = tag.strip_suffix('k')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        return base.to_owned();
    }
    name.to_owned()
}

pub fn pi_choice(model: &str, thinking: bool) -> Choice {
    let effort = if thinking { "Think" } else { "Fast" };
    Choice {
        id: format!("{model}#{effort}"),
        family: pi_display_name(model),
        effort: effort.into(),
    }
}

fn pi_catalog(bytes: &[u8]) -> Result<Catalog> {
    #[derive(Deserialize)]
    struct Response {
        ok: bool,
        models: Vec<String>,
    }
    let response: Response = serde_json::from_slice(bytes)?;
    if !response.ok {
        bail!("Ollama model lookup failed");
    }
    Ok(response
        .models
        .into_iter()
        .filter(|name| {
            crate::config::validate_provider_model(name).is_ok()
                && !name.contains('#')
                && !name.to_ascii_lowercase().contains("cloud")
        })
        .take(1024)
        .map(|name| vec![pi_choice(&name, false), pi_choice(&name, true)])
        .collect())
}

pub struct Discovery {
    pi: bool,
    child: Option<Child>,
    exit_status: Option<std::process::ExitStatus>,
    pub out: Option<ChildStdout>,
    pub err: Option<ChildStderr>,
    data: Vec<u8>,
    stderr: Vec<u8>,
    start: Instant,
}
impl Discovery {
    pub fn start(pi: bool) -> Result<Self> {
        let mut command = if pi {
            let mut cmd = std::process::Command::new(std::env::current_exe()?);
            cmd.arg("--ollama-models");
            cmd
        } else {
            let mut cmd = crate::agy::command()?;
            cmd.arg("models");
            cmd
        };
        let mut child = command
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
            pi,
            child: Some(child),
            exit_status: None,
            out,
            err,
            data: Vec::new(),
            stderr: Vec::new(),
            start: Instant::now(),
        })
    }
    fn terminate_with(&mut self, wait_inline: bool) {
        if let Some(child) = self.child.take() {
            // Leader is kept unreaped until now, so its PGID cannot be reused.
            crate::agy::terminate_group(child, wait_inline);
        }
        self.out = None;
        self.err = None;
    }
    fn terminate(&mut self) {
        self.terminate_with(false);
    }
    pub fn shutdown(mut self) {
        self.terminate_with(true);
    }
    pub fn check(&mut self) -> Result<Option<Catalog>> {
        crate::agy::drain_pipe(&mut self.out, &mut self.data, MAX_CATALOG_BYTES + 1, false);
        crate::agy::drain_pipe(&mut self.err, &mut self.stderr, MAX_ERR_BYTES, true);
        if self.data.len() > MAX_CATALOG_BYTES {
            self.terminate();
            bail!("Model catalog too large");
        }
        if self.start.elapsed() > Duration::from_secs(20) {
            self.terminate();
            bail!("Model lookup timed out")
        }
        if self.out.is_some() {
            // Keep the leader unreaped while stdout is still open (e.g., a descendant
            // inherited the pipe) so timeout/Drop can safely signal its process group.
            return Ok(None);
        }
        let status = match self.exit_status {
            Some(status) => status,
            None => {
                let Some(child) = self.child.as_mut() else {
                    return Ok(None);
                };
                let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) else {
                    self.terminate();
                    bail!("Invalid model lookup process ID");
                };
                match rustix::process::waitid(
                    rustix::process::WaitId::Pid(pid),
                    rustix::process::WaitIdOptions::EXITED
                        | rustix::process::WaitIdOptions::NOHANG
                        | rustix::process::WaitIdOptions::NOWAIT,
                ) {
                    Ok(None) => return Ok(None),
                    Ok(Some(_)) => {
                        // Signal remaining process-group members before reaping the leader.
                        // Descendants may ignore TERM, so follow with KILL while the leader
                        // still reserves the PGID.
                        let _ =
                            rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
                        let _ =
                            rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
                        let Some(status) = child.try_wait()? else {
                            return Ok(None);
                        };
                        self.child = None;
                        self.exit_status = Some(status);
                        status
                    }
                    Err(rustix::io::Errno::INTR) => return Ok(None),
                    Err(e) => {
                        self.terminate();
                        return Err(e.into());
                    }
                }
            }
        };
        if !status.success() {
            let msg = String::from_utf8_lossy(&self.stderr).trim().to_owned();
            if msg.is_empty() {
                bail!("Model lookup failed");
            }
            bail!("Model lookup failed: {msg}");
        }
        let catalog = if self.pi {
            pi_catalog(&self.data)?
        } else {
            parse(&String::from_utf8_lossy(&self.data))
        };
        if catalog.is_empty() {
            bail!("No available models")
        }
        Ok(Some(catalog))
    }
}
impl Drop for Discovery {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[derive(Default)]
pub struct Picker {
    pub active: Choice,
    pub groups: Catalog,
    pub open: bool,
    pub failed: bool,
    pub cache_stale: bool,
    pub family: usize,
    pub level: usize,
    pub first: usize,
    pub right: bool,
}
impl Picker {
    pub fn load() -> Self {
        let (groups, cache_stale) = load_catalog().unwrap_or_else(|| (Vec::new(), true));
        let mut picker = Self {
            active: saved().unwrap_or_default(),
            groups,
            cache_stale,
            ..Self::default()
        };
        if !picker.groups.is_empty() {
            picker.align();
        }
        picker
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
    fn pi_catalog_keeps_local_tags_separate_from_agy() {
        let result = pi_catalog(
            br#"{"ok":true,"models":["qwen3.5:4b","bad id","remote:cloud","droppy-qwen:16k"]}"#,
        )
        .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0][0], pi_choice("qwen3.5:4b", false));
        assert_eq!(result[1][1], pi_choice("droppy-qwen:16k", true));
        assert!(!result[0][0].valid());
    }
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
        assert_eq!(c[1][0].family, "Other (Thinking)");
    }

    #[test]
    fn preserves_non_effort_parentheticals() {
        let c = parse("foo-low  Foo (Preview)\nbar-high  Bar (Preview) - High\n");
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0][0],
            Choice {
                family: "Foo (Preview)".into(),
                effort: "Low".into(),
                id: "foo-low".into()
            }
        );
        assert_eq!(c[0][0].title(), "Foo (Preview)");
        assert_eq!(c[1][0].family, "Bar (Preview)");
        assert_eq!(c[1][0].effort, "High");
    }

    #[test]
    fn rejects_unknown_fields_in_saved_choice() {
        assert!(
            serde_json::from_str::<Choice>(r#"{"id":"a","family":"b","effort":"c","extra":1}"#)
                .is_err()
        );
        assert!(serde_json::from_str::<Choice>(r#"{"id":"a","family":"b","effort":"c"}"#).is_ok());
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
    #[test]
    fn discovery_keeps_leader_unreaped_while_descendant_holds_stdout_and_cleans_up() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & echo $!; exit 0"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let leader_pid = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        fcntl_setfl(&out, OFlags::NONBLOCK).unwrap();
        fcntl_setfl(&err, OFlags::NONBLOCK).unwrap();
        let mut disc = Discovery {
            pi: false,
            child: Some(child),
            exit_status: None,
            out: Some(out),
            err: Some(err),
            data: Vec::new(),
            stderr: Vec::new(),
            start: Instant::now(),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let grandchild_pid: i32 = loop {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for leader exit"
            );
            assert!(disc.check().unwrap().is_none());
            assert!(
                disc.child.is_some(),
                "leader must remain unreaped while stdout is open"
            );
            assert!(disc.exit_status.is_none());
            let leader_exited = matches!(
                rustix::process::waitid(
                    rustix::process::WaitId::Pid(leader_pid),
                    rustix::process::WaitIdOptions::EXITED
                        | rustix::process::WaitIdOptions::NOHANG
                        | rustix::process::WaitIdOptions::NOWAIT,
                ),
                Ok(Some(_))
            );
            if leader_exited
                && let Ok(text) = std::str::from_utf8(&disc.data)
                && let Some(line) = text.lines().next()
                && let Ok(pid) = line.trim().parse::<i32>()
            {
                break pid;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(
            disc.out.is_some(),
            "grandchild should still hold stdout open"
        );
        assert!(disc.check().unwrap().is_none());
        assert!(disc.child.is_some());
        drop(disc);
        let dead_deadline = Instant::now() + Duration::from_secs(2);
        let pid = rustix::process::Pid::from_raw(grandchild_pid).unwrap();
        loop {
            let alive = rustix::process::test_kill_process(pid).is_ok()
                && std::fs::read_to_string(format!("/proc/{grandchild_pid}/stat"))
                    .is_ok_and(|stat| !stat.contains(") Z "));
            if !alive {
                break;
            }
            assert!(
                Instant::now() < dead_deadline,
                "grandchild was not terminated"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    #[test]
    fn discovery_sigkills_term_ignoring_grandchild_before_reaping() {
        let mut child = std::process::Command::new("sh")
            .args([
                "-c",
                "(trap '' TERM; exec sleep 30) >/dev/null 2>&1 & echo $!; exit 1",
            ])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        fcntl_setfl(&out, OFlags::NONBLOCK).unwrap();
        fcntl_setfl(&err, OFlags::NONBLOCK).unwrap();
        let mut disc = Discovery {
            pi: false,
            child: Some(child),
            exit_status: None,
            out: Some(out),
            err: Some(err),
            data: Vec::new(),
            stderr: Vec::new(),
            start: Instant::now(),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = loop {
            match disc.check() {
                Ok(None) => {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for discovery exit"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                other => break other,
            }
        };
        assert!(result.is_err());
        assert!(disc.child.is_none());
        let grandchild_pid: i32 = std::str::from_utf8(&disc.data)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = rustix::process::Pid::from_raw(grandchild_pid).unwrap();
        loop {
            let alive = rustix::process::test_kill_process(pid).is_ok()
                && std::fs::read_to_string(format!("/proc/{grandchild_pid}/stat"))
                    .is_ok_and(|stat| !stat.contains(") Z "));
            if !alive {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "TERM-ignoring grandchild was not killed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    proptest::proptest! {
        #[test]
        fn parse_models_produces_unique_valid_ids_and_bounded_picker(
            text in "[a-zA-Z0-9 ()_\\-/\n]{0,256}",
            steps in proptest::collection::vec(-5isize..=5, 0..16),
        ) {
            let catalog = parse(&text);
            proptest::prop_assert!(catalog.iter().map(Vec::len).sum::<usize>() <= 1024);
            let mut seen = std::collections::HashSet::new();
            for group in &catalog {
                for choice in group {
                    proptest::prop_assert!(validate_id(&choice.id));
                    proptest::prop_assert!(seen.insert(choice.id.as_str()));
                }
            }
            if !catalog.is_empty() {
                let mut picker = Picker {
                    groups: catalog,
                    open: true,
                    right: false,
                    family: 0,
                    level: 0,
                    active: Choice::default(),
                    failed: false,
                    cache_stale: false,
                    first: 0,
                };
                for step in steps {
                    picker.right = step.abs() % 2 == 1;
                    picker.step(step.signum());
                    proptest::prop_assert!(picker.family < picker.groups.len());
                    proptest::prop_assert!(picker.level < picker.groups[picker.family].len());
                }
            }
        }
    }
}
