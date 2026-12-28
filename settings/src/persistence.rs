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
use toml_edit::{DocumentMut, TableLike};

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
            "The Dropy configuration directory must be owned by you and writable only by you"
        );
        dir.try_lock()
            .context("Another settings window is saving")?;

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
        if old.is_some_and(|item| item.to_string() == value.to_string()) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Appearance, Material};
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn saves_privately_and_respects_limit_after_adding_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("dropy/config.toml");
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
            "# header\nstart_expanded = false # toggle\n[appearance]\nmaterial = 'clear' # skin\naccent = '#0099ff'\n",
            "# header\nstart_expanded = false # toggle\nappearance = { material = 'clear', accent = '#0099ff' } # skin\n",
        ] {
            fs::write(&path, text).unwrap();
            let cfg = Config::load_from(&path).unwrap();
            let mut next = cfg.clone();
            next.start_expanded = true;
            next.appearance = Some(Appearance {
                material: Material::Smoke,
                blur: 6,
                ..Appearance::default()
            });
            next.save_to(&cfg, &path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.contains("# header\nstart_expanded = true # toggle"));
            assert!(saved.contains("# skin"));
            assert!(!saved.contains("accent"));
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
}
