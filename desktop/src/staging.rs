//! Files that must be renamed atomically need a name on the target filesystem.
//! Keep them locked until persist/drop so a later launch can reclaim crash debris.
use std::{fs, io, path::Path};
use tempfile::NamedTempFile;

const PREFIX: &str = ".filesmith-stage-";
const RANDOM: usize = 16;

pub fn create(dir: &Path) -> io::Result<NamedTempFile> {
    let tmp = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(RANDOM)
        .tempfile_in(dir)?;
    #[cfg(target_os = "linux")]
    {
        tmp.as_file().lock()?;
        // A concurrent cleanup may have acquired the lock first.
        if !same_file(tmp.as_file(), tmp.path()) {
            return Err(io::Error::other("Staging file was moved"));
        }
    }
    Ok(tmp)
}

#[cfg(target_os = "linux")]
pub fn same_file(file: &fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((file.metadata(), path.symlink_metadata()), (Ok(a), Ok(b))
        if a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(target_os = "linux")]
pub fn cleanup(dir: &Path) {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name
            .as_encoded_bytes()
            .strip_prefix(PREFIX.as_bytes())
            .is_some_and(|suffix| {
                suffix.len() == RANDOM && suffix.iter().all(u8::is_ascii_alphanumeric)
            })
        {
            continue;
        }
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_file())
            && let Ok(file) = fs::File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
            && file.metadata().is_ok_and(|m| {
                m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() }
            })
            && file.try_lock().is_ok()
            && same_file(&file, &path)
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_reclaims_abandoned_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let live = create(dir).unwrap();
        let (abandoned, path) = create(dir).unwrap().keep().unwrap();
        drop(abandoned);
        let link = dir.join(format!("{PREFIX}0123456789abcdef"));
        std::os::unix::fs::symlink(live.path(), &link).unwrap();
        let unrelated = [
            ".tmpA12345",
            ".filesmith-stage-notes",
            "filesmith",
            "update.json",
        ];
        for name in unrelated {
            fs::write(dir.join(name), b"keep").unwrap();
        }
        cleanup(dir);
        assert!(!path.exists());
        assert!(live.path().is_file());
        assert!(link.is_symlink());
        for name in unrelated {
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"keep");
        }
    }
}
