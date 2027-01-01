//! Local gzip-compressed version history stored under XDG state (never in the user's folder).
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    env, fs,
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_VERSIONS: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct VersionEntry {
    pub id: String,
    pub timestamp: u64,
    pub words: usize,
    pub bytes: usize,
    pub hash: u64,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    versions: Vec<VersionEntry>,
    #[serde(default)]
    seq: u64,
}

fn state_root() -> Option<PathBuf> {
    if rune::is_headless() && env::var_os("XDG_STATE_HOME").is_none() {
        return None;
    }
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))?;
    let dir = if cfg!(feature = "dev") {
        "filesmith-dev/history"
    } else {
        "filesmith/history"
    };
    Some(base.join(dir))
}

fn dir_for_in(root: &Path, path: &Path) -> PathBuf {
    let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    root.join(format!("{:016x}", h.finish()))
}

fn hash_bytes(s: &str) -> u64 {
    // FNV-1a 64-bit so hashes stay deterministic across restarts.
    let mut h = 0xcbf29ce484222325u64;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub(crate) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_mtime_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn read_index(dir: &Path) -> Index {
    fs::read(dir.join("index.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_index(dir: &Path, index: &Index) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, index)?;
    tmp.flush()?;
    tmp.persist(dir.join("index.json")).map_err(|e| e.error)?;
    Ok(())
}

fn write_blob(dir: &Path, id: &str, content: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut gz = GzEncoder::new(&mut tmp, Compression::fast());
        gz.write_all(content.as_bytes())?;
        gz.finish()?;
    }
    tmp.flush()?;
    tmp.persist(dir.join(format!("{id}.gz")))
        .map_err(|e| e.error)?;
    Ok(())
}

fn read_blob(dir: &Path, id: &str) -> io::Result<String> {
    let bytes = fs::read(dir.join(format!("{id}.gz")))?;
    let mut gz = GzDecoder::new(bytes.as_slice());
    let mut out = String::new();
    gz.read_to_string(&mut out)?;
    Ok(out)
}

pub(crate) fn list(path: &Path) -> Vec<VersionEntry> {
    let Some(root) = state_root() else {
        return Vec::new();
    };
    list_in(&root, path)
}

fn list_in(root: &Path, path: &Path) -> Vec<VersionEntry> {
    read_index(&dir_for_in(root, path)).versions
}

pub(crate) fn load(path: &Path, id: &str) -> io::Result<String> {
    let root = state_root().ok_or_else(|| io::Error::other("History unavailable"))?;
    load_in(&root, path, id)
}

fn load_in(root: &Path, path: &Path, id: &str) -> io::Result<String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid version id",
        ));
    }
    read_blob(&dir_for_in(root, path), id)
}

pub(crate) fn record_baseline(path: &Path, original_content: &str) {
    let Some(root) = state_root() else { return };
    let ts = file_mtime_secs(path).unwrap_or_else(|| now_secs().saturating_sub(1));
    let dir = dir_for_in(&root, path);
    let index = read_index(&dir);
    let hash = hash_bytes(original_content);
    if index.versions.first().is_some_and(|v| v.hash == hash) {
        return;
    }
    let label = if index.versions.is_empty() {
        "Original"
    } else {
        "Before edit"
    };
    let _ = record_in(&root, path, original_content, label, ts);
}

pub(crate) fn record(path: &Path, content: &str, label: &str) -> Option<VersionEntry> {
    let root = state_root()?;
    record_in(&root, path, content, label, now_secs())
        .ok()
        .flatten()
}

fn record_in(
    root: &Path,
    path: &Path,
    content: &str,
    label: &str,
    timestamp: u64,
) -> io::Result<Option<VersionEntry>> {
    let dir = dir_for_in(root, path);
    let mut index = read_index(&dir);
    let hash = hash_bytes(content);
    if let Some(latest) = index.versions.first()
        && latest.hash == hash
    {
        return Ok(None);
    }
    index.seq += 1;
    let id = format!("{timestamp}-{}", index.seq);
    write_blob(&dir, &id, content)?;
    let entry = VersionEntry {
        id,
        timestamp,
        words: content.split_whitespace().count(),
        bytes: content.len(),
        hash,
        label: label.to_owned(),
    };
    index.versions.insert(0, entry.clone());
    if index.versions.len() > MAX_VERSIONS {
        for old in index.versions.drain(MAX_VERSIONS..) {
            let _ = fs::remove_file(dir.join(format!("{}.gz", old.id)));
        }
    }
    write_index(&dir, &index)?;
    Ok(Some(entry))
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + i64::from(m <= 2), m, d)
}

fn local_parts(unix_secs: u64) -> (i64, u32, u32, u32, u32) {
    #[cfg(target_os = "linux")]
    unsafe {
        let t = unix_secs as libc::time_t;
        let mut tm = std::mem::zeroed::<libc::tm>();
        if !libc::localtime_r(&t, &mut tm).is_null() {
            return (
                i64::from(tm.tm_year) + 1900,
                (tm.tm_mon + 1) as u32,
                tm.tm_mday as u32,
                tm.tm_hour as u32,
                tm.tm_min as u32,
            );
        }
    }
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (secs / 3600) as u32, ((secs % 3600) / 60) as u32)
}

pub(crate) fn format_time(timestamp: u64, now: u64) -> String {
    let age = now.saturating_sub(timestamp);
    if age < 60 {
        return "Just now".into();
    }
    if age < 3600 {
        let mins = age / 60;
        return if mins == 1 {
            "1 min ago".into()
        } else {
            format!("{mins} min ago")
        };
    }
    let (ty, tm, td, th, tmin) = local_parts(timestamp);
    let (ny, nm, nd, _, _) = local_parts(now);
    if (ty, tm, td) == (ny, nm, nd) {
        return format!("Today, {th:02}:{tmin:02}");
    }
    let month = match tm {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    if ty == ny {
        format!("{month} {td}, {th:02}:{tmin:02}")
    } else {
        format!("{month} {td}, {ty}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_dedupes_loads_and_prunes_versions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        let file = dir.path().join("notes.md");

        let v1 = record_in(&root, &file, "hello world", "Original", 1000)
            .unwrap()
            .unwrap();
        // Identical content is never duplicated.
        assert!(
            record_in(&root, &file, "hello world", "Dup", 2000)
                .unwrap()
                .is_none()
        );
        let v2 = record_in(&root, &file, "hello world 2", "Saved", 1065)
            .unwrap()
            .unwrap();
        assert_eq!(load_in(&root, &file, &v1.id).unwrap(), "hello world");
        assert_eq!(load_in(&root, &file, &v2.id).unwrap(), "hello world 2");
        assert_eq!(list_in(&root, &file)[0].id, v2.id);

        // Pruning caps stored history at MAX_VERSIONS and removes old blobs.
        for i in 0..MAX_VERSIONS + 5 {
            record_in(
                &root,
                &file,
                &format!("revision {i}"),
                "Saved",
                2000 + i as u64 * 100,
            )
            .unwrap();
        }
        let entries = list_in(&root, &file);
        assert_eq!(entries.len(), MAX_VERSIONS);
        assert!(load_in(&root, &file, &v1.id).is_err());
        assert_eq!(
            load_in(&root, &file, &entries[0].id).unwrap(),
            format!("revision {}", MAX_VERSIONS + 4)
        );
    }

    #[test]
    fn formats_relative_and_calendar_timestamps() {
        assert_eq!(format_time(1000, 1020), "Just now");
        assert_eq!(format_time(1000, 1060), "1 min ago");
        assert_eq!(format_time(1000, 1300), "5 min ago");
        assert!(format_time(1_700_000_000, 1_700_000_000 + 86_400 * 10).contains(','));
    }
}
