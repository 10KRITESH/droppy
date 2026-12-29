use super::Choice;
use anyhow::{Result, bail};
use rustix::fs::OFlags;
use std::{fs, os::unix::fs::OpenOptionsExt, path::PathBuf};
pub(super) fn location() -> Option<PathBuf> {
    Some(crate::config::state_dir()?.join("model.json"))
}
pub(super) fn saved() -> Option<Choice> {
    read_choice(&location()?)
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
}
