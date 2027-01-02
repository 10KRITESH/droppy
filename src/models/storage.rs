use super::{Catalog, Choice, MAX_CATALOG_BYTES};
use anyhow::{Result, bail};
use rustix::fs::OFlags;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const CACHE_TTL_SECS: u64 = 30 * 60;
const MAX_CATALOG_ITEMS: usize = 1024;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CachedCatalog {
    pub saved_at: u64,
    pub groups: Catalog,
}

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(super) fn location() -> Option<PathBuf> {
    Some(crate::config::state_dir()?.join("model.json"))
}
pub(super) fn cache_location() -> Option<PathBuf> {
    Some(crate::config::state_dir()?.join("models_cache.json"))
}
pub(super) fn saved() -> Option<Choice> {
    read_choice(&location()?)
}
pub(super) fn load_catalog() -> Option<(Catalog, bool)> {
    read_catalog(&cache_location()?, unix_secs_now())
}

fn validate_catalog(groups: &[Vec<Choice>]) -> bool {
    if groups.is_empty() {
        return false;
    }
    let mut count = 0usize;
    let mut seen = HashSet::new();
    for group in groups {
        if group.is_empty() {
            return false;
        }
        for item in group {
            count += 1;
            if count > MAX_CATALOG_ITEMS || !item.valid() || !seen.insert(item.id.as_str()) {
                return false;
            }
        }
    }
    true
}

fn read_catalog(path: &std::path::Path, now_secs: u64) -> Option<(Catalog, bool)> {
    use std::io::Read;
    match crate::config::parent_dir_is_private(path) {
        Some(true) => {}
        Some(false) => {
            crate::log::line("models: unsafe state directory permissions; skipping catalog cache");
            return None;
        }
        None => return None,
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_CATALOG_BYTES as u64 {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_CATALOG_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_CATALOG_BYTES {
        return None;
    }
    let Ok(cached) = serde_json::from_slice::<CachedCatalog>(&buf) else {
        crate::log::line("models: invalid models_cache.json; ignoring cache");
        return None;
    };
    if !validate_catalog(&cached.groups) {
        crate::log::line("models: models_cache.json failed validation; ignoring cache");
        return None;
    }
    let stale = now_secs < cached.saved_at || now_secs - cached.saved_at >= CACHE_TTL_SECS;
    Some((cached.groups, stale))
}

pub(super) fn save_catalog(path: &std::path::Path, groups: &[Vec<Choice>]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::DirBuilderExt;
    if !validate_catalog(groups) {
        bail!("Invalid model catalog");
    }
    let bytes = serde_json::to_vec(&CachedCatalog {
        saved_at: unix_secs_now(),
        groups: groups.to_vec(),
    })?;
    if bytes.len() > MAX_CATALOG_BYTES {
        bail!("Model catalog cache too large");
    }
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing state directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let tmp = path.with_extension(format!("{}.{stamp}.tmp", std::process::id()));
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        let dir = fs::File::open(parent)?;
        fs::rename(&tmp, path)?;
        dir.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn read_choice(path: &std::path::Path) -> Option<Choice> {
    use std::io::Read;
    match crate::config::parent_dir_is_private(path) {
        Some(true) => {}
        Some(false) => {
            crate::log::line("models: unsafe state directory permissions; using default");
            return None;
        }
        None => return None,
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut buf = Vec::new();
    file.take(4097).read_to_end(&mut buf).ok()?;
    if buf.len() > 4096 {
        return None;
    }
    let Ok(choice) = serde_json::from_slice::<Choice>(&buf) else {
        crate::log::line("models: invalid saved model.json; using default");
        return None;
    };
    if !choice.valid() {
        crate::log::line("models: saved model.json failed validation; using default");
        return None;
    }
    Some(choice)
}
pub(super) fn save(path: &std::path::Path, choice: &Choice) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::DirBuilderExt;
    if !choice.valid() {
        bail!("Invalid model choice");
    }
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing state directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let tmp = path.with_extension(format!("{}.{stamp}.tmp", std::process::id()));
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        file.write_all(&serde_json::to_vec(choice)?)?;
        file.sync_all()?;
        let dir = fs::File::open(parent)?;
        fs::rename(&tmp, path)?;
        dir.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn state_roundtrip_rejects_links_and_large_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("model.json");
        save(&path, &Choice::default()).unwrap();
        assert_eq!(read_choice(&path), Some(Choice::default()));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_choice(&link).is_none());
        fs::write(&path, vec![b' '; 4097]).unwrap();
        assert!(read_choice(&path).is_none());
        let bad = Choice {
            family: "x".repeat(129),
            ..Choice::default()
        };
        assert!(save(&path, &bad).is_err());
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(read_choice(&path).is_none());
        let bad_ctrl = Choice {
            effort: "low\n".into(),
            ..Choice::default()
        };
        assert!(save(&path, &bad_ctrl).is_err());
    }

    #[test]
    fn saved_choice_rejects_unknown_fields_and_unsafe_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("model.json");
        fs::write(
            &path,
            r#"{"id":"a","family":"b","effort":"c","extra":true}"#,
        )
        .unwrap();
        assert!(read_choice(&path).is_none());
        fs::write(&path, serde_json::to_vec(&Choice::default()).unwrap()).unwrap();
        assert!(read_choice(&path).is_some());
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(read_choice(&path).is_none());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(read_choice(&path).is_some());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn catalog_cache_roundtrip_staleness_and_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("models_cache.json");
        let groups = vec![vec![
            Choice::default(),
            Choice {
                id: "gemini-helium-high".into(),
                family: "Gemini Helium".into(),
                effort: "High".into(),
            },
        ]];
        save_catalog(&path, &groups).unwrap();
        let now = unix_secs_now();
        assert_eq!(read_catalog(&path, now), Some((groups.clone(), false)));
        assert_eq!(
            read_catalog(&path, now + CACHE_TTL_SECS),
            Some((groups.clone(), true))
        );
        // Clock skew backward treats cache as stale rather than immortal.
        assert_eq!(
            read_catalog(&path, now.saturating_sub(10)),
            Some((groups, true))
        );
        // Reject symlinks, empty groups, duplicate IDs, and unknown fields.
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_catalog(&link, now).is_none());
        assert!(save_catalog(&path, &[]).is_err());
        assert!(save_catalog(&path, &[vec![]]).is_err());
        let dup = vec![vec![Choice::default(), Choice::default()]];
        assert!(save_catalog(&path, &dup).is_err());
        fs::write(&path, r#"{"saved_at":1,"groups":[],"extra":true}"#).unwrap();
        assert!(read_catalog(&path, now).is_none());
    }
}
