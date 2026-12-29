// Tiny capped diagnostic log in ~/.local/state/droppy/droppy.log.
// Never log prompt text, drafts, model outputs, or screenshot contents.
use rustix::fs::OFlags;
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_LOG_BYTES: u64 = 64 * 1024;
static LOCK: Mutex<()> = Mutex::new(());

pub fn line(message: &str) {
    let Some(dir) = crate::config::state_dir() else {
        return;
    };
    write_line(&dir.join("droppy.log"), message);
}

fn write_line(path: &Path, message: &str) {
    let Ok(_guard) = LOCK.lock() else {
        return;
    };
    if let Some(parent) = path.parent()
        && fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .is_err()
    {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let sanitized: String = message
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(512)
        .collect();
    let record = format!("[{ts}] {sanitized}\n");
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.is_file() {
            return;
        }
        if meta.len().saturating_add(record.len() as u64) > MAX_LOG_BYTES {
            let rotated = path.with_extension("log.1");
            if fs::rename(path, rotated).is_err() {
                return;
            }
        }
    }
    let Ok(mut file) = fs::File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
    else {
        return;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len().saturating_add(record.len() as u64) <= MAX_LOG_BYTES)
        || rustix::fs::fchmod(&file, rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR).is_err()
    {
        return;
    }
    let _ = file.write_all(record.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_strips_control_chars() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        let path = dir.join("droppy.log");
        write_line(&path, "hello\nworld\x07\u{202E}\u{2066}!");
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("helloworld!"));
        assert!(!content.contains('\x07'));
        assert!(!content.contains('\u{202E}'));
        assert!(!content.contains('\u{2066}'));
        fs::write(&path, vec![b'x'; MAX_LOG_BYTES as usize]).unwrap();
        write_line(&path, "after rotation");
        assert!(path.with_extension("log.1").is_file());
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("after rotation")
        );
        // Blocked rotation target (nonempty dir at log.1) must stop appending.
        let blocked = dir.join("blocked");
        fs::create_dir_all(&blocked).unwrap();
        let b_log = blocked.join("droppy.log");
        let b_rot = blocked.join("droppy.log.1");
        fs::create_dir_all(b_rot.join("keep")).unwrap();
        fs::write(&b_log, vec![b'x'; MAX_LOG_BYTES as usize]).unwrap();
        write_line(&b_log, "must not append");
        assert_eq!(fs::metadata(&b_log).unwrap().len(), MAX_LOG_BYTES);
    }
}
