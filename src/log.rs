// Tiny capped diagnostic log in ~/.local/state/dropy/dropy.log.
// Never log prompt text, drafts, model outputs, or screenshot contents.
use rustix::fs::OFlags;
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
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
    write_line(&dir.join("dropy.log"), message);
}

fn write_line(path: &Path, message: &str) {
    let Ok(_guard) = LOCK.lock() else {
        return;
    };
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_extension("log.1");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(path, rotated);
        }
    }
    let Ok(mut file) = fs::File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(path)
    else {
        return;
    };
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let sanitized: String = message
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(512)
        .collect();
    let _ = writeln!(file, "[{ts}] {sanitized}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_strips_control_chars() {
        let dir = std::env::temp_dir().join(format!("dropy-log-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dropy.log");
        write_line(&path, "hello\nworld\x07!");
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains("helloworld!"));
        assert!(!content.contains('\x07'));
        fs::write(&path, vec![b'x'; MAX_LOG_BYTES as usize]).unwrap();
        write_line(&path, "after rotation");
        assert!(path.with_extension("log.1").is_file());
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("after rotation")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
