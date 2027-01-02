//! Write only the preferences that changed. Keep unrelated comments, formatting
//! and omitted defaults intact, including when editing an existing inline table.
use crate::config::{Config, config_path, is_protected};
use anyhow::{Context, Result, ensure};
use rustix::fs::OFlags;
use std::{
    fs::{DirBuilder, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};
use tempfile::NamedTempFile;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

impl Config {
    pub fn save(&self, previous: &Config) -> Result<()> {
        let path = config_path().context("Config path unavailable")?;
        self.save_to(previous, &path)
    }

    fn save_to(&self, previous: &Config, path: &Path) -> Result<()> {
        let parent = path.parent().context("Missing config directory")?;
        ensure!(
            parent.is_absolute(),
            "Expected an absolute config directory"
        );
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        // Lock the stable directory inode, not the file that is about to be replaced.
        let dir = File::options()
            .read(true)
            .custom_flags((OFlags::DIRECTORY | OFlags::NOFOLLOW).bits() as i32)
            .open(parent)?;
        let meta = dir.metadata()?;
        ensure!(
            meta.uid() == rustix::process::getuid().as_raw() && meta.mode() & 0o022 == 0,
            "The droppy configuration directory must be owned by you and writable only by you"
        );
        dir.try_lock()
            .context("Another settings window is saving")?;
        // Release flock explicitly on return so a concurrent fork/exec child
        // briefly holding a duplicated fd cannot pin the lock after close(dir).
        struct DirUnlock<'a>(&'a File);
        impl Drop for DirUnlock<'_> {
            fn drop(&mut self) {
                let _ = self.0.unlock();
            }
        }
        let _unlock = DirUnlock(&dir);

        let original = Self::read_text(path).map_err(anyhow::Error::msg)?;
        let current = Self::parse(&original).map_err(anyhow::Error::msg)?;
        let before = previous.editable();
        let after = self.editable();
        ensure!(
            current.editable() == before,
            "Settings changed on disk. Reload before saving."
        );
        if before == after {
            return Ok(());
        }
        let mut document = original.parse::<DocumentMut>()?;
        let old = toml::to_string(&before)?.parse::<DocumentMut>()?;
        let new = toml::to_string(&after)?.parse::<DocumentMut>()?;
        apply_changes(document.as_table_mut(), old.as_table(), new.as_table());
        let text = document.to_string();
        let validated = Self::parse(&text).map_err(anyhow::Error::msg)?;
        ensure!(validated.editable() == after, "Settings failed validation");

        let mut tmp = NamedTempFile::new_in(parent)?;
        tmp.write_all(text.as_bytes())?;
        tmp.as_file().sync_all()?;
        ensure!(
            Self::read_text(path).map_err(anyhow::Error::msg)? == original,
            "Settings changed during save. Reload before saving."
        );
        // Best-effort 0o600 backup of the previous config before replacing it.
        if let Ok(mut bak_tmp) = NamedTempFile::new_in(parent)
            && bak_tmp.write_all(original.as_bytes()).is_ok()
            && bak_tmp.as_file().sync_all().is_ok()
        {
            let _ = bak_tmp.persist(path.with_extension("toml.bak"));
        }
        tmp.persist(path)?;
        dir.sync_all()?;
        Ok(())
    }

    // Never serialize the six mandatory exclusions as custom entries.
    pub(crate) fn editable(&self) -> Self {
        let mut cfg = self.clone();
        cfg.ignore_windows.retain(|s| !is_protected(s));
        cfg
    }
}

fn apply_changes(doc: &mut dyn TableLike, before: &dyn TableLike, after: &dyn TableLike) {
    for (key, _) in before.iter() {
        if !after.contains_key(key) {
            doc.remove(key);
        }
    }
    for (key, value) in after.iter() {
        let old = before.get(key);
        // Display for a TOML table omits nested tables. Compare their fields recursively.
        if !value.is_table() && old.is_some_and(|item| item.to_string() == value.to_string()) {
            continue;
        }
        if let Some(dest) = doc.get_mut(key) {
            if let (Some(dst), Some(src), Some(next)) = (
                dest.as_table_like_mut(),
                old.and_then(|item| item.as_table_like()),
                value.as_table_like(),
            ) {
                apply_changes(dst, src, next);
                continue;
            }
            if let (Some(dst), Some(src), Some(next)) = (
                dest.as_array_of_tables_mut(),
                old.and_then(Item::as_array_of_tables),
                value.as_array_of_tables(),
            ) {
                apply_table_array_changes(dst, src, next);
                continue;
            }
            if let (Some(dst), Some(src), Some(next)) = (
                dest.as_value_mut().and_then(Value::as_array_mut),
                old.and_then(item_tables),
                item_tables(value),
            ) && dst.iter().all(Value::is_inline_table)
            {
                apply_inline_table_array_changes(dst, &src, &next);
                continue;
            }
            if let (Some(dst), Some(src)) = (dest.as_value_mut(), value.as_value()) {
                let decor = dst.decor().clone();
                *dst = src.clone();
                *dst.decor_mut() = decor;
                continue;
            }
        }
        doc.insert(key, value.clone());
    }
}

fn item_tables(item: &Item) -> Option<Vec<&dyn TableLike>> {
    if let Some(arr) = item.as_array_of_tables() {
        return Some(arr.iter().map(|t| t as &dyn TableLike).collect());
    }
    if let Some(arr) = item.as_value().and_then(Value::as_array)
        && arr.iter().all(Value::is_inline_table)
    {
        return Some(
            arr.iter()
                .filter_map(Value::as_inline_table)
                .map(|t| t as &dyn TableLike)
                .collect(),
        );
    }
    None
}

fn table_name(table: &dyn TableLike) -> Option<&str> {
    table.get("name")?.as_str()
}

fn table_snapshot(table: &dyn TableLike) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = table
        .iter()
        .map(|(k, v)| (k.to_owned(), v.to_string()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn match_tables(src: &[&dyn TableLike], next: &[&dyn TableLike]) -> Vec<Option<usize>> {
    let old_count = src.len();
    let new_count = next.len();
    let src_snaps: Vec<_> = src.iter().map(|t| table_snapshot(*t)).collect();
    let next_snaps: Vec<_> = next.iter().map(|t| table_snapshot(*t)).collect();
    let mut matches = vec![None; new_count];
    let mut used = vec![false; old_count];

    // 1. Match by exact `name` (preferring an unchanged entry when duplicates exist).
    for new_idx in 0..new_count {
        let Some(name) = table_name(next[new_idx]) else {
            continue;
        };
        let found = (0..old_count)
            .find(|&old_idx| {
                !used[old_idx]
                    && table_name(src[old_idx]) == Some(name)
                    && src_snaps[old_idx] == next_snaps[new_idx]
            })
            .or_else(|| {
                (0..old_count)
                    .find(|&old_idx| !used[old_idx] && table_name(src[old_idx]) == Some(name))
            });
        if let Some(old_idx) = found {
            matches[new_idx] = Some(old_idx);
            used[old_idx] = true;
        }
    }

    // 2. Fall back to index equality when lengths match, EXCEPT for named
    //    entries so replacing [A, B] with [A, C] never transfers B's comments to C.
    if old_count == new_count {
        for idx in 0..new_count {
            if matches[idx].is_none()
                && !used[idx]
                && table_name(next[idx]).is_none()
                && table_name(src[idx]).is_none()
            {
                matches[idx] = Some(idx);
                used[idx] = true;
            }
        }
    }

    // 3. Fall back to unchanged value equality.
    for new_idx in 0..new_count {
        if matches[new_idx].is_some() {
            continue;
        }
        if let Some(old_idx) =
            (0..old_count).find(|&i| !used[i] && src_snaps[i] == next_snaps[new_idx])
        {
            matches[new_idx] = Some(old_idx);
            used[old_idx] = true;
        }
    }

    matches
}

fn clear_positions(table: &mut Table) {
    table.set_position(None);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(sub) => clear_positions(sub),
            Item::ArrayOfTables(arr) => {
                for sub in arr.iter_mut() {
                    clear_positions(sub);
                }
            }
            _ => {}
        }
    }
}

fn apply_table_array_changes(dst: &mut ArrayOfTables, src: &ArrayOfTables, next: &ArrayOfTables) {
    let src_tables: Vec<&dyn TableLike> = src.iter().map(|t| t as &dyn TableLike).collect();
    let next_tables: Vec<&dyn TableLike> = next.iter().map(|t| t as &dyn TableLike).collect();
    let matches = match_tables(&src_tables, &next_tables);

    // Record original document positions so reordered entries keep valid
    // ordering relative to unrelated tables and keep their own subtables attached.
    let orig_positions: Vec<Option<isize>> = dst.iter().map(Table::position).collect();
    let mut existing: Vec<Option<Table>> = Vec::with_capacity(dst.len());
    while !dst.is_empty() {
        existing.push(Some(dst.remove(0)));
    }

    let reordered = matches
        .iter()
        .enumerate()
        .any(|(new_idx, old)| old.is_some_and(|old_idx| old_idx != new_idx));

    for (new_idx, next_table) in next.iter().enumerate() {
        let mut table = match matches[new_idx].and_then(|old_idx| {
            existing
                .get_mut(old_idx)
                .and_then(Option::take)
                .map(|t| (old_idx, t))
        }) {
            Some((old_idx, mut old_table)) => {
                let src_table = src.get(old_idx).unwrap();
                if table_snapshot(src_table) != table_snapshot(next_table) {
                    apply_changes(&mut old_table, src_table, next_table);
                }
                old_table
            }
            None => {
                let mut added = next_table.clone();
                clear_positions(&mut added);
                added
            }
        };

        if reordered {
            let slot_pos = orig_positions.get(new_idx).copied().flatten();
            clear_positions(&mut table);
            table.set_position(slot_pos);
        }
        dst.push(table);
    }
}

fn table_like_to_inline_table(table: &dyn TableLike) -> InlineTable {
    let mut out = InlineTable::new();
    for (k, v) in table.iter() {
        if let Ok(val) = v.clone().into_value() {
            out.insert(k, val);
        }
    }
    out.fmt();
    out
}

fn apply_inline_table_array_changes(
    dst: &mut Array,
    src: &[&dyn TableLike],
    next: &[&dyn TableLike],
) {
    let matches = match_tables(src, next);
    let mut existing: Vec<Option<Value>> = Vec::with_capacity(dst.len());
    while !dst.is_empty() {
        existing.push(Some(dst.remove(0)));
    }

    for (new_idx, next_table) in next.iter().enumerate() {
        match matches[new_idx].and_then(|old_idx| {
            existing
                .get_mut(old_idx)
                .and_then(Option::take)
                .map(|v| (old_idx, v))
        }) {
            Some((old_idx, mut val)) => {
                if let Some(dst_table) = val.as_inline_table_mut()
                    && table_snapshot(src[old_idx]) != table_snapshot(*next_table)
                {
                    apply_changes(dst_table, src[old_idx], *next_table);
                }
                dst.push_formatted(val);
            }
            None => {
                dst.push(table_like_to_inline_table(*next_table));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Appearance, AppearancePreset, Material, PromptAttach, QuickPrompt};
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn pi_local_changes_round_trip_without_touching_standard_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for original in [
            "[provider]\nactive='pi'\nmodel='other/model' # keep\n",
            "provider={active='pi',model='other/model'} # keep\n",
        ] {
            fs::write(&path, original).unwrap();
            let before = Config::parse(original).unwrap();
            let mut next = before.clone();
            next.provider.pi_local = Some(crate::config::PiLocal {
                model: "qwen3.5:4b".into(),
                ..Default::default()
            });
            next.save_to(&before, &path).unwrap();
            let mut changed = next.clone();
            changed.provider.pi_local.as_mut().unwrap().temperature = 3;
            changed.provider.pi_project = Some(dir.path().display().to_string());
            changed.provider.pi_files_only = true;
            changed.provider.pi_web = true;
            changed.provider.pi_desktop = true;
            changed.save_to(&next, &path).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("# keep"));
            assert_eq!(Config::parse(&text).unwrap(), changed);
            before.save_to(&changed, &path).unwrap();
        }
    }

    #[test]
    fn saves_privately_and_respects_limit_after_adding_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("droppy/config.toml");
        let mut cfg = Config {
            appearance: Some(Appearance::default()),
            start_expanded: true,
            ignore_windows: (0..64).map(|i| format!("private-{i}")).collect(),
            ..Config::default()
        };
        cfg.save_to(&Config::default(), &path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        cfg.ignore_windows.extend(Config::default().ignore_windows);
        assert_eq!(
            Config::parse(&toml::to_string_pretty(&cfg.editable()).unwrap()).unwrap(),
            cfg
        );
        assert_eq!(Config::load_from(&path).unwrap(), cfg);
        let mut next = cfg.clone();
        next.notify_on_permission = true;
        next.save_to(&cfg, &path).unwrap();
        assert_eq!(Config::load_from(&path).unwrap(), next);
        assert!(!fs::read_to_string(&path).unwrap().contains("keepassxc"));
    }

    #[test]
    fn preserves_comments_and_removes_optional_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        for text in [
            "# header\nstart_expanded = false # toggle\n[appearance]\nmaterial = 'clear' # skin\nblur = 12\n",
            "# header\nstart_expanded = false # toggle\nappearance = { material = 'clear', blur = 12 } # skin\n",
        ] {
            fs::write(&path, text).unwrap();
            let cfg = Config::load_from(&path).unwrap();
            let mut next = cfg.clone();
            next.start_expanded = true;
            next.sandbox_default = true;
            next.appearance = Some(Appearance {
                material: Material::Smoke,
                blur: 6,
                ..Appearance::default()
            });
            next.save_to(&cfg, &path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.contains("# header\nstart_expanded = true # toggle"));
            assert!(saved.contains("# skin"));
            assert!(!saved.contains("auto_approve_default"));
            assert_eq!(Config::load_from(&path).unwrap(), next);
            Config::default().save_to(&next, &path).unwrap();
            assert_eq!(Config::load_from(&path).unwrap(), Config::default());
        }
    }

    #[test]
    fn never_overwrites_invalid_stale_or_linked_preferences() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let before = Config::default();
        let next = Config {
            start_expanded: true,
            ..before.clone()
        };
        for text in ["screen_capture='auto'", "invalid = ", "bad_key=false"] {
            fs::write(&path, text).unwrap();
            assert!(next.save_to(&before, &path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        fs::remove_file(&path).unwrap();
        symlink(tmp.path().join("nonexistent"), &path).unwrap();
        assert!(next.save_to(&before, &path).is_err());
        assert!(path.is_symlink());
    }

    #[test]
    fn rejects_concurrent_and_invalid_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let before = Config::default();
        let mut next = Config {
            notify_on_finish: true,
            ..before.clone()
        };
        let lock = File::open(tmp.path()).unwrap();
        lock.try_lock().unwrap();
        assert!(next.save_to(&before, &path).is_err());
        drop(lock);
        next.appearance = Some(Appearance {
            opacity: 101,
            ..Default::default()
        });
        assert!(next.save_to(&before, &path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn editing_preset_preserves_sibling_comment() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let text = "\
# first preset
[[presets]]
name = \"Focus\"
[presets.appearance]
material = 'clear' # focus material
blur = 16

# second preset
[[presets]]
name = \"Night\"
[presets.appearance]
material = 'smoke' # night material
";
        fs::write(&path, text).unwrap();
        let before = Config::load_from(&path).unwrap();
        let mut after = before.clone();
        after.presets[0].appearance.blur = 24;
        after.save_to(&before, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# first preset"));
        assert!(saved.contains("# focus material"));
        assert!(saved.contains("blur = 24"));
        assert!(saved.contains("# second preset"));
        assert!(saved.contains("# night material"));
        assert_eq!(Config::load_from(&path).unwrap(), after);
    }

    #[test]
    fn appending_quick_prompt_preserves_existing_comments() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let text = "\
# explain shortcut
[[quick_prompts]]
name = \"Explain\"
prompt = \"Explain this\" # body comment
";
        fs::write(&path, text).unwrap();
        let before = Config::load_from(&path).unwrap();
        let mut after = before.clone();
        after.quick_prompts.push(QuickPrompt {
            name: "Fix".into(),
            prompt: "Fix this bug".into(),
            attach: PromptAttach::None,
        });
        after.save_to(&before, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# explain shortcut"));
        assert!(saved.contains("# body comment"));
        assert!(saved.contains("Fix this bug"));
        assert_eq!(Config::load_from(&path).unwrap(), after);
    }

    #[test]
    fn deleting_first_preset_preserves_remaining_comment() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let text = "\
# first preset
[[presets]]
name = \"Focus\"
[presets.appearance]
material = 'clear'

# second preset
[[presets]]
name = \"Night\"
[presets.appearance]
material = 'smoke' # keep night
";
        fs::write(&path, text).unwrap();
        let before = Config::load_from(&path).unwrap();
        let mut after = before.clone();
        after.presets.remove(0);
        after.save_to(&before, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("Focus"));
        assert!(saved.contains("# second preset"));
        assert!(saved.contains("# keep night"));
        assert_eq!(Config::load_from(&path).unwrap(), after);
    }

    #[test]
    fn reordering_presets_preserves_comments_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let text = "\
# alpha header
[[presets]]
name = \"Alpha\"
[presets.appearance]
material = 'clear' # alpha note

# beta header
[[presets]]
name = \"Beta\"
[presets.appearance]
material = 'smoke' # beta note
";
        fs::write(&path, text).unwrap();
        let before = Config::load_from(&path).unwrap();
        let mut after = before.clone();
        after.presets = vec![
            AppearancePreset {
                name: "Beta".into(),
                appearance: Appearance {
                    material: Material::Smoke,
                    ..Appearance::default()
                },
            },
            AppearancePreset {
                name: "Alpha".into(),
                appearance: Appearance {
                    material: Material::Clear,
                    ..Appearance::default()
                },
            },
        ];
        after.save_to(&before, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let beta_pos = saved.find("# beta header").unwrap();
        let alpha_pos = saved.find("# alpha header").unwrap();
        assert!(beta_pos < alpha_pos);
        assert!(saved.contains("# beta note"));
        assert!(saved.contains("# alpha note"));
        assert_eq!(Config::load_from(&path).unwrap(), after);
    }

    #[test]
    fn replacing_named_table_entry_does_not_transfer_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = "\
# alpha header
[[presets]]
name = \"Alpha\"
[presets.appearance]
material = 'clear'

# beta secret comment
[[presets]]
name = \"Beta\"
[presets.appearance]
material = 'smoke'
";
        fs::write(&path, text).unwrap();
        let before = Config::load_from(&path).unwrap();
        let mut after = before.clone();
        after.presets = vec![
            AppearancePreset {
                name: "Alpha".into(),
                appearance: Appearance {
                    material: Material::Clear,
                    ..Appearance::default()
                },
            },
            AppearancePreset {
                name: "Gamma".into(),
                appearance: Appearance {
                    material: Material::Solid,
                    ..Appearance::default()
                },
            },
        ];
        after.save_to(&before, &path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# alpha header"), "{saved}");
        assert!(!saved.contains("# beta secret comment"), "{saved}");
        assert_eq!(Config::load_from(&path).unwrap(), after);
    }
}
