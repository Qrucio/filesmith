//! Pure ZIP archive engine built on the open-source `zip` crate.
//! Handles fast central-directory indexing, safe streaming extraction,
//! bounded in-app previews, CRC-32 integrity checks, and atomic updates
//! via `raw_copy_file` (no recompression for untouched entries).

use crate::engine::{self, Kind, Result};
use crate::syntax::Lang;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

pub const MAX_TEXT_PREVIEW_BYTES: usize = 64 * 1024;
pub const MAX_COPY_TEXT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IMAGE_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_OPEN_TAB_BYTES: u64 = 256 * 1024 * 1024;
const COPY_BUF: usize = 64 * 1024;
const MAX_EXTRACT_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const ZIP64_THRESHOLD: u64 = 0xFFFF_FFFF;

#[derive(Clone, Debug)]
pub struct ArchiveEntry {
    /// Index in the underlying `ZipArchive`, or `None` for synthesized folders.
    pub zip_index: Option<usize>,
    /// Normalized forward-slash path with no leading or trailing slash.
    pub path: String,
    pub name: String,
    /// Parent directory path (`""` for root items).
    pub parent: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub encrypted: bool,
    pub method: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
    pub unix_mode: Option<u32>,
    /// Formatted `YYYY-MM-DD HH:MM` or empty if absent.
    pub modified_label: String,
    /// Comparable key (`YYYYMMDDHHMMSS`) for fast sorting.
    pub modified_key: u64,
    pub comment: String,
}

impl ArchiveEntry {
    pub fn savings_pct(&self) -> Option<i32> {
        if self.is_dir || self.uncompressed_size == 0 || self.method == "Stored" {
            return None;
        }
        savings_pct(self.uncompressed_size, self.compressed_size)
    }

    pub fn kind_hint(&self) -> Option<Kind> {
        if self.is_dir {
            return None;
        }
        Kind::of(Path::new(&self.name)).ok()
    }
}

#[derive(Clone, Debug, Default)]
pub struct DirStats {
    pub file_count: usize,
    pub dir_count: usize,
    pub uncompressed: u64,
    pub compressed: u64,
    pub encrypted_count: usize,
    pub latest_modified_key: u64,
    pub latest_modified_label: String,
    /// Breakdown by broad file category: `(label, count, uncompressed_bytes)`.
    pub categories: Vec<(&'static str, usize, u64)>,
}

#[derive(Clone, Debug)]
pub struct ArchiveIndex {
    pub file_size: u64,
    pub comment: String,
    pub entries: Vec<ArchiveEntry>,
    pub children: HashMap<String, Vec<usize>>,
    pub dir_stats: HashMap<String, DirStats>,
    pub total_files: usize,
    pub total_dirs: usize,
    pub total_uncompressed: u64,
    pub total_compressed: u64,
    pub encrypted_count: usize,
    /// `(method_name, file_count)` sorted descending by count.
    pub methods: Vec<(String, usize)>,
    path_map: HashMap<String, usize>,
}

pub fn savings_pct(uncompressed: u64, compressed: u64) -> Option<i32> {
    if uncompressed == 0 {
        return None;
    }
    let ratio = (compressed as f64 / uncompressed as f64) * 100.0;
    let saved = (100.0 - ratio).round() as i32;
    Some(saved.clamp(-999, 100))
}

pub fn format_unix_mode(mode: u32) -> String {
    let kind = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

pub fn method_label(method: CompressionMethod) -> String {
    match method {
        CompressionMethod::Stored => "Stored".into(),
        CompressionMethod::Deflated => "Deflate".into(),
        other => {
            #[allow(deprecated)]
            match other.to_u16() {
                9 => "Deflate64".into(),
                12 => "BZip2".into(),
                14 => "LZMA".into(),
                93 => "Zstd".into(),
                99 => "AES".into(),
                id => format!("Method {id}"),
            }
        }
    }
}

/// Convert days since 1970-01-01 to proleptic Gregorian `(year, month, day)`.
/// Uses Howard Hinnant's `civil_from_days` algorithm (UTC).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Convert proleptic Gregorian `(year, month, day)` to days since 1970-01-01.
/// Uses Howard Hinnant's `days_from_civil` algorithm (UTC).
#[cfg(any(target_os = "linux", test))]
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Convert a disk `SystemTime` to a DOS ZIP `DateTime` (UTC, 2-second granularity).
fn system_time_to_dos(mtime: SystemTime) -> Option<DateTime> {
    let dur = mtime.duration_since(UNIX_EPOCH).ok()?;
    let secs = i64::try_from(dur.as_secs()).ok()?;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    if !(1980..=2107).contains(&year) {
        return None;
    }
    let hour = (secs_of_day / 3600) as u8;
    let minute = ((secs_of_day % 3600) / 60) as u8;
    let second = ((secs_of_day % 60) & !1) as u8;
    DateTime::from_date_and_time(year as u16, month as u8, day as u8, hour, minute, second).ok()
}

/// Convert a DOS ZIP `DateTime` back to Unix epoch seconds (UTC).
#[cfg(any(target_os = "linux", test))]
fn dos_to_unix_secs(dt: DateTime) -> Option<i64> {
    if !dt.is_valid() {
        return None;
    }
    let year = dt.year() as i64;
    if !(1980..=2107).contains(&year) {
        return None;
    }
    let days = days_from_civil(year, dt.month() as u32, dt.day() as u32);
    Some(
        days * 86_400
            + (dt.hour() as i64) * 3600
            + (dt.minute() as i64) * 60
            + (dt.second() as i64).min(58),
    )
}

#[cfg(target_os = "linux")]
fn restore_mtime(path: &Path, dt: Option<DateTime>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Some(secs) = dt.and_then(dos_to_unix_secs) else {
        return;
    };
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: secs as libc::time_t,
            tv_nsec: 0,
        },
    ];
    unsafe {
        let _ = libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0);
    }
}

#[cfg(not(target_os = "linux"))]
fn restore_mtime(_path: &Path, _dt: Option<DateTime>) {}

fn format_datetime(dt: Option<DateTime>) -> (String, u64) {
    let Some(dt) = dt else {
        return (String::new(), 0);
    };
    if dt.year() < 1980 || dt.month() == 0 || dt.day() == 0 {
        return (String::new(), 0);
    }
    let label = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute()
    );
    let key = (dt.year() as u64) * 10_000_000_000
        + (dt.month() as u64) * 100_000_000
        + (dt.day() as u64) * 1_000_000
        + (dt.hour() as u64) * 10_000
        + (dt.minute() as u64) * 100
        + (dt.second() as u64);
    (label, key)
}

fn normalize_lookup_path(raw: &str) -> String {
    raw.replace('\\', "/").trim_matches('/').to_owned()
}

fn validate_archive_path(raw: &str) -> Result<String> {
    if raw.contains('\0') {
        return Err("Archive path cannot contain null bytes.".into());
    }
    let cleaned = raw.replace('\\', "/");
    let trimmed = cleaned.trim_matches('/');
    if trimmed.is_empty() {
        return Err("Archive path cannot be empty.".into());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("Archive path contains an invalid segment.".into());
        }
        parts.push(seg);
    }
    Ok(parts.join("/"))
}

fn normalize_zip_path(raw: &str) -> Option<(String, bool)> {
    let is_dir = raw.ends_with('/') || raw.ends_with('\\');
    let cleaned = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for seg in cleaned.split('/') {
        if seg.is_empty() || seg == "." || seg.contains('\0') {
            continue;
        }
        if seg == ".." {
            // Do not allow traversal segments in normalized display paths.
            return None;
        }
        // Strip Windows drive prefix like "C:" if present at root.
        if parts.is_empty() && seg.len() == 2 && seg.as_bytes()[1] == b':' {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join("/"), is_dir))
}

/// Strict zip-slip guard: validates that an archive entry resolves to a clean
/// relative path strictly inside the destination folder.
pub fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let (norm, _) = normalize_zip_path(raw)?;
    let mut out = PathBuf::new();
    for part in norm.split('/') {
        let comp = Path::new(part);
        let mut iter = comp.components();
        match (iter.next(), iter.next()) {
            (Some(Component::Normal(name)), None) => out.push(name),
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn split_parent_name(norm: &str) -> (String, String) {
    match norm.rsplit_once('/') {
        Some((parent, name)) => (parent.to_owned(), name.to_owned()),
        None => (String::new(), norm.to_owned()),
    }
}

fn category_for_entry(name: &str) -> &'static str {
    let ext = engine::extension(Path::new(name));
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "heic" | "heif" | "bmp" | "ico"
        | "tiff" | "tif" | "svg" | "qoi" => "Images",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "ogv" | "flv" | "mpeg" | "mpg" => "Video",
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "aiff" | "wma" => "Audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "rtf" => "Documents",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "h" | "cpp" | "cc" | "hpp"
        | "java" | "kt" | "swift" | "rb" | "php" | "sh" | "bash" | "zsh" | "sql" | "html"
        | "htm" | "css" | "scss" | "json" | "toml" | "yaml" | "yml" | "xml" | "md" | "markdown"
        | "txt" | "csv" | "tsv" | "log" | "ini" | "cfg" => "Code & Text",
        "zip" | "tar" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar" => "Archives",
        _ => "Other",
    }
}

fn add_category(map: &mut BTreeMap<&'static str, (usize, u64)>, cat: &'static str, bytes: u64) {
    let slot = map.entry(cat).or_default();
    slot.0 += 1;
    slot.1 = slot.1.saturating_add(bytes);
}

fn sorted_categories(map: &BTreeMap<&'static str, (usize, u64)>) -> Vec<(&'static str, usize, u64)> {
    let mut out: Vec<_> = map.iter().map(|(&k, &(c, b))| (k, c, b)).collect();
    out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));
    out
}

impl ArchiveIndex {
    /// Read only the central directory headers. Never decompresses entries.
    pub fn read(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let file_size = file.metadata()?.len();
        let mut archive = ZipArchive::new(BufReader::with_capacity(64 * 1024, file))
            .map_err(|e| format!("Could not read ZIP archive: {e}"))?;
        let comment = String::from_utf8_lossy(archive.comment()).trim().to_owned();

        let count = archive.len();
        let mut entries: Vec<ArchiveEntry> = Vec::with_capacity(count);
        let mut seen_dirs: HashMap<String, usize> = HashMap::new();
        let mut methods_map: HashMap<String, usize> = HashMap::new();
        let mut total_files = 0usize;
        let mut total_uncompressed = 0u64;
        let mut total_compressed = 0u64;
        let mut encrypted_count = 0usize;

        for i in 0..count {
            let Ok(entry) = archive.by_index_raw(i) else {
                continue;
            };
            let raw_name = entry.name();
            let Some((norm, trailing_slash)) = normalize_zip_path(raw_name) else {
                continue;
            };
            let is_dir = trailing_slash || entry.is_dir();
            let unix_mode = entry.unix_mode();
            let is_symlink = unix_mode.is_some_and(|m| (m & 0o170000) == 0o120000);
            let (parent, name) = split_parent_name(&norm);
            let (modified_label, modified_key) = format_datetime(entry.last_modified());
            let method = method_label(entry.compression());
            let encrypted = entry.encrypted();
            let entry_comment = entry.comment().trim().to_owned();

            // Synthesize any missing parent folders immediately.
            ensure_parents(&parent, &mut entries, &mut seen_dirs);

            if is_dir {
                if let Some(&existing_idx) = seen_dirs.get(&norm) {
                    // Upgrade synthetic folder with real central-directory metadata.
                    let existing = &mut entries[existing_idx];
                    existing.zip_index = Some(i);
                    existing.modified_label = modified_label;
                    existing.modified_key = modified_key;
                    existing.unix_mode = unix_mode;
                    existing.comment = entry_comment;
                } else {
                    let idx = entries.len();
                    seen_dirs.insert(norm.clone(), idx);
                    entries.push(ArchiveEntry {
                        zip_index: Some(i),
                        path: norm,
                        name,
                        parent,
                        is_dir: true,
                        is_symlink: false,
                        encrypted: false,
                        method: String::new(),
                        compressed_size: 0,
                        uncompressed_size: 0,
                        crc32: 0,
                        unix_mode,
                        modified_label,
                        modified_key,
                        comment: entry_comment,
                    });
                }
                continue;
            }

            let uncompressed_size = entry.size();
            let compressed_size = entry.compressed_size();
            total_files += 1;
            total_uncompressed = total_uncompressed.saturating_add(uncompressed_size);
            total_compressed = total_compressed.saturating_add(compressed_size);
            if encrypted {
                encrypted_count += 1;
            }
            *methods_map.entry(method.clone()).or_default() += 1;

            entries.push(ArchiveEntry {
                zip_index: Some(i),
                path: norm,
                name,
                parent,
                is_dir: false,
                is_symlink,
                encrypted,
                method,
                compressed_size,
                uncompressed_size,
                crc32: entry.crc32(),
                unix_mode,
                modified_label,
                modified_key,
                comment: entry_comment,
            });
        }

        // Build direct children index and recursive folder stats in one pass.
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        let mut cat_maps: HashMap<String, BTreeMap<&'static str, (usize, u64)>> = HashMap::new();
        let mut dir_stats: HashMap<String, DirStats> = HashMap::new();
        let mut total_dirs = 0usize;

        for (idx, entry) in entries.iter().enumerate() {
            children.entry(entry.parent.clone()).or_default().push(idx);
            if entry.is_dir {
                total_dirs += 1;
            }
            // Bubble stats up to every ancestor directory including root "".
            let cat = if entry.is_dir {
                None
            } else {
                Some(category_for_entry(&entry.name))
            };
            let mut ancestor = entry.parent.as_str();
            loop {
                let st = dir_stats.entry(ancestor.to_owned()).or_default();
                if entry.is_dir {
                    st.dir_count += 1;
                } else {
                    st.file_count += 1;
                    st.uncompressed = st.uncompressed.saturating_add(entry.uncompressed_size);
                    st.compressed = st.compressed.saturating_add(entry.compressed_size);
                    if entry.encrypted {
                        st.encrypted_count += 1;
                    }
                    if entry.modified_key > st.latest_modified_key {
                        st.latest_modified_key = entry.modified_key;
                        st.latest_modified_label = entry.modified_label.clone();
                    }
                    if let Some(c) = cat {
                        add_category(
                            cat_maps.entry(ancestor.to_owned()).or_default(),
                            c,
                            entry.uncompressed_size,
                        );
                    }
                }
                if ancestor.is_empty() {
                    break;
                }
                ancestor = ancestor.rsplit_once('/').map_or("", |(p, _)| p);
            }
        }
        for (dir, map) in &cat_maps {
            if let Some(st) = dir_stats.get_mut(dir) {
                st.categories = sorted_categories(map);
            }
        }
        // Populate synthesized folders (those without an explicit ZIP directory timestamp)
        // with the latest modification time of their descendant files.
        for entry in &mut entries {
            if entry.is_dir && entry.modified_key == 0
                && let Some(st) = dir_stats.get(&entry.path)
                && st.latest_modified_key > 0
            {
                entry.modified_key = st.latest_modified_key;
                entry.modified_label = st.latest_modified_label.clone();
            }
        }

        let mut methods: Vec<(String, usize)> = methods_map.into_iter().collect();
        methods.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut path_map = HashMap::with_capacity(entries.len());
        for (idx, entry) in entries.iter().enumerate() {
            path_map.entry(entry.path.clone()).or_insert(idx);
        }

        Ok(Self {
            file_size,
            comment,
            entries,
            children,
            dir_stats,
            total_files,
            total_dirs,
            total_uncompressed,
            total_compressed,
            encrypted_count,
            methods,
            path_map,
        })
    }

    #[allow(dead_code)]
    pub fn has_path(&self, path: &str) -> bool {
        self.find_entry(path).is_some()
    }

    pub fn find_entry(&self, path: &str) -> Option<usize> {
        let norm = normalize_lookup_path(path);
        if norm.is_empty() {
            return None;
        }
        self.path_map.get(&norm).copied()
    }

    /// Power-user query filter supporting space-separated AND terms,
    /// `ext:rs` / `ext:png,webp`, `type:image|video|audio|doc|code|archive|dir|folder|pdf|text`,
    /// size comparisons (`>1mb`, `>=500kb`, `<10kb`, `<=0b`), and flags
    /// (`is:encrypted`, `is:dir`, `is:file`, `is:stored`, `is:deflate`).
    pub fn matches_query(&self, entry_idx: usize, raw_query: &str) -> bool {
        let Some(entry) = self.entries.get(entry_idx) else {
            return false;
        };
        let q = raw_query.trim();
        if q.is_empty() {
            return true;
        }
        let name_lower = entry.name.to_lowercase();
        let path_lower = entry.path.to_lowercase();
        let entry_ext = if entry.is_dir {
            String::new()
        } else {
            engine::extension(Path::new(&entry.name))
        };
        let effective_size = if entry.is_dir {
            self.dir_stats
                .get(&entry.path)
                .map_or(0, |s| s.uncompressed)
        } else {
            entry.uncompressed_size
        };

        for raw_tok in q.split_whitespace() {
            let tok_lower = raw_tok.to_lowercase();
            if let Some(rest) = tok_lower.strip_prefix("ext:") {
                let exts: Vec<&str> = rest
                    .split(',')
                    .map(|s| s.trim().trim_start_matches('.'))
                    .filter(|s| !s.is_empty())
                    .collect();
                if exts.is_empty() {
                    continue;
                }
                if entry.is_dir || !exts.iter().any(|e| entry_ext == *e) {
                    return false;
                }
                continue;
            }
            if let Some(kind) = tok_lower.strip_prefix("type:") {
                let kind = kind.trim();
                if kind.is_empty() {
                    continue;
                }
                let ok = match kind {
                    "dir" | "folder" | "directory" => entry.is_dir,
                    "file" => !entry.is_dir,
                    "pdf" => !entry.is_dir && entry_ext == "pdf",
                    "image" | "img" | "images" => {
                        !entry.is_dir && category_for_entry(&entry.name) == "Images"
                    }
                    "video" | "vid" | "videos" => {
                        !entry.is_dir && category_for_entry(&entry.name) == "Video"
                    }
                    "audio" | "sound" | "music" => {
                        !entry.is_dir && category_for_entry(&entry.name) == "Audio"
                    }
                    "doc" | "docs" | "document" | "documents" => {
                        !entry.is_dir && category_for_entry(&entry.name) == "Documents"
                    }
                    "code" => {
                        !entry.is_dir
                            && (category_for_entry(&entry.name) == "Code & Text"
                                || Lang::from_path(Path::new(&entry.name)).is_some())
                    }
                    "text" | "txt" => {
                        !entry.is_dir
                            && (matches!(
                                entry_ext.as_str(),
                                "txt" | "md" | "markdown" | "mdown" | "mkd" | "csv" | "tsv"
                                    | "log" | "rst" | "rtf" | "ini" | "cfg" | "env"
                            ) || Lang::from_path(Path::new(&entry.name)).is_some())
                    }
                    "archive" | "archives" | "zip" => {
                        !entry.is_dir && category_for_entry(&entry.name) == "Archives"
                    }
                    _ => false,
                };
                if !ok {
                    return false;
                }
                continue;
            }
            if let Some(flag) = tok_lower.strip_prefix("is:") {
                let flag = flag.trim();
                if flag.is_empty() {
                    continue;
                }
                let ok = match flag {
                    "encrypted" | "locked" => entry.encrypted,
                    "dir" | "folder" => entry.is_dir,
                    "file" => !entry.is_dir,
                    "stored" => !entry.is_dir && entry.method.eq_ignore_ascii_case("stored"),
                    "deflate" | "deflated" => {
                        !entry.is_dir && entry.method.eq_ignore_ascii_case("deflate")
                    }
                    "symlink" | "link" => entry.is_symlink,
                    _ => false,
                };
                if !ok {
                    return false;
                }
                continue;
            }
            if let Some((op, threshold)) = parse_size_filter(&tok_lower) {
                let ok = match op {
                    SizeOp::Gt => (effective_size as f64) > threshold,
                    SizeOp::Ge => (effective_size as f64) >= threshold,
                    SizeOp::Lt => (effective_size as f64) < threshold,
                    SizeOp::Le => (effective_size as f64) <= threshold,
                };
                if !ok {
                    return false;
                }
                continue;
            }
            if !name_lower.contains(&tok_lower) && !path_lower.contains(&tok_lower) {
                return false;
            }
        }
        true
    }

    pub fn dir_children(&self, dir: &str) -> &[usize] {
        self.children.get(dir).map_or(&[], Vec::as_slice)
    }

    pub fn stats(&self, dir: &str) -> DirStats {
        self.dir_stats.get(dir).cloned().unwrap_or_default()
    }

    pub fn overall_savings_pct(&self) -> Option<i32> {
        savings_pct(self.total_uncompressed, self.total_compressed)
    }

    /// Returns all entry indices strictly inside `dir` (or all entries if `dir` is empty).
    pub fn subtree_entries(&self, dir: &str) -> Vec<usize> {
        let prefix = if dir.is_empty() {
            None
        } else {
            Some(format!("{dir}/"))
        };
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                if e.is_dir {
                    return false;
                }
                match &prefix {
                    None => true,
                    Some(p) => e.path.starts_with(p),
                }
            })
            .map(|(i, _)| i)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeOp {
    Gt,
    Ge,
    Lt,
    Le,
}

fn parse_size_filter(tok: &str) -> Option<(SizeOp, f64)> {
    let (op, rest) = if let Some(r) = tok.strip_prefix(">=") {
        (SizeOp::Ge, r)
    } else if let Some(r) = tok.strip_prefix("<=") {
        (SizeOp::Le, r)
    } else if let Some(r) = tok.strip_prefix('>') {
        (SizeOp::Gt, r)
    } else if let Some(r) = tok.strip_prefix('<') {
        (SizeOp::Lt, r)
    } else {
        return None;
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let split_idx = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let (num_str, unit_str) = rest.split_at(split_idx);
    if num_str.is_empty() {
        return None;
    }
    let value: f64 = num_str.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let mult = match unit_str.trim() {
        "" | "b" => 1.0,
        "k" | "kb" => 1_000.0,
        "m" | "mb" => 1_000_000.0,
        "g" | "gb" => 1_000_000_000.0,
        "kib" => 1_024.0,
        "mib" => 1_048_576.0,
        "gib" => 1_073_741_824.0,
        _ => return None,
    };
    Some((op, value * mult))
}

fn ensure_parents(
    parent: &str,
    entries: &mut Vec<ArchiveEntry>,
    seen_dirs: &mut HashMap<String, usize>,
) {
    if parent.is_empty() || seen_dirs.contains_key(parent) {
        return;
    }
    let mut built = String::new();
    for seg in parent.split('/') {
        let prev = built.clone();
        if !built.is_empty() {
            built.push('/');
        }
        built.push_str(seg);
        if !seen_dirs.contains_key(&built) {
            let idx = entries.len();
            seen_dirs.insert(built.clone(), idx);
            entries.push(ArchiveEntry {
                zip_index: None,
                path: built.clone(),
                name: seg.to_owned(),
                parent: prev,
                is_dir: true,
                is_symlink: false,
                encrypted: false,
                method: String::new(),
                compressed_size: 0,
                uncompressed_size: 0,
                crc32: 0,
                unix_mode: None,
                modified_label: String::new(),
                modified_key: 0,
                comment: String::new(),
            });
        }
    }
}

#[derive(Clone, Debug)]
pub enum PreviewData {
    Image {
        rgba: image::RgbaImage,
        width: u32,
        height: u32,
    },
    Svg {
        rgba: Option<(image::RgbaImage, u32, u32)>,
        dims: Option<String>,
        text: String,
        truncated: bool,
        render_error: Option<String>,
    },
    Text {
        text: String,
        lang: Option<Lang>,
        truncated: bool,
    },
    Encrypted,
    TooLarge {
        bytes: u64,
    },
    Binary {
        kind_label: &'static str,
        bytes: u64,
    },
    Unsupported {
        reason: String,
    },
}

fn is_probably_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.contains(&0) {
        return false;
    }
    let mut valid_len = bytes.len();
    if let Err(e) = std::str::from_utf8(bytes) {
        // Allow a truncated trailing UTF-8 sequence at the read cap.
        if e.error_len().is_none() && e.valid_up_to() + 4 >= bytes.len() {
            valid_len = e.valid_up_to();
        } else {
            return false;
        }
    }
    let text = &bytes[..valid_len];
    let control = text
        .iter()
        .filter(|&&b| b < 0x09 || (b > 0x0d && b < 0x20))
        .count();
    control * 20 <= text.len()
}

fn binary_label(name: &str) -> &'static str {
    match engine::extension(Path::new(name)).as_str() {
        "pdf" => "PDF document",
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "ogv" => "Video",
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "aac" => "Audio",
        "zip" => "ZIP archive",
        "docx" => "Word document",
        "xlsx" => "Spreadsheet",
        "pptx" => "Presentation",
        "ttf" | "otf" | "woff" | "woff2" => "Font file",
        "wasm" => "WebAssembly module",
        "so" | "dylib" | "dll" | "exe" | "bin" => "Binary file",
        _ => "Binary file",
    }
}

/// Lazily decompress just enough of one entry to render an instant preview.
pub fn load_preview(archive_path: &Path, entry: &ArchiveEntry) -> PreviewData {
    if entry.is_dir {
        return PreviewData::Unsupported {
            reason: "Folder".into(),
        };
    }
    if entry.encrypted {
        return PreviewData::Encrypted;
    }
    let Some(zip_index) = entry.zip_index else {
        return PreviewData::Unsupported {
            reason: "Virtual entry".into(),
        };
    };
    let ext = engine::extension(Path::new(&entry.name));
    let is_svg = ext == "svg";
    let is_image_ext = matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "ico" | "tiff" | "tif" | "tga" | "qoi" | "pnm"
            | "ppm" | "pgm" | "pbm"
    );
    let is_known_binary = matches!(
        ext.as_str(),
        "pdf" | "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "ogv" | "mp3" | "flac" | "wav"
            | "ogg" | "oga" | "opus" | "m4a" | "aac" | "zip" | "docx" | "xlsx" | "pptx" | "gz"
            | "bz2" | "xz" | "zst" | "7z" | "rar" | "ttf" | "otf" | "woff" | "woff2" | "exe"
            | "dll" | "so" | "dylib" | "wasm" | "bin"
    );

    if is_known_binary && !is_image_ext {
        return PreviewData::Binary {
            kind_label: binary_label(&entry.name),
            bytes: entry.uncompressed_size,
        };
    }
    if is_image_ext && entry.uncompressed_size > MAX_IMAGE_PREVIEW_BYTES {
        return PreviewData::TooLarge {
            bytes: entry.uncompressed_size,
        };
    }

    let file = match File::open(archive_path) {
        Ok(f) => f,
        Err(e) => {
            return PreviewData::Unsupported {
                reason: e.to_string(),
            };
        }
    };
    let mut archive = match ZipArchive::new(BufReader::with_capacity(COPY_BUF, file)) {
        Ok(a) => a,
        Err(e) => {
            return PreviewData::Unsupported {
                reason: e.to_string(),
            };
        }
    };
    let zf = match archive.by_index(zip_index) {
        Ok(z) => z,
        Err(e) => {
            return PreviewData::Unsupported {
                reason: e.to_string(),
            };
        }
    };

    if is_svg {
        let cap = crate::svg_preview::MAX_SVG_BYTES;
        if entry.uncompressed_size > cap {
            return PreviewData::TooLarge {
                bytes: entry.uncompressed_size,
            };
        }
        let mut buf = Vec::new();
        if let Err(e) = zf.take(cap + 1).read_to_end(&mut buf) {
            return PreviewData::Unsupported {
                reason: e.to_string(),
            };
        }
        if buf.len() as u64 > cap {
            return PreviewData::TooLarge {
                bytes: entry.uncompressed_size,
            };
        }
        let (rgba, render_error) = match crate::svg_preview::rasterize_rgba(&buf, 384) {
            Ok((im, w, h)) => (Some((im, w, h)), None),
            Err(e) => (None, Some(e)),
        };
        let truncated = buf.len() > MAX_TEXT_PREVIEW_BYTES;
        let text_slice = if truncated {
            &buf[..MAX_TEXT_PREVIEW_BYTES]
        } else {
            &buf[..]
        };
        let text = match std::str::from_utf8(text_slice) {
            Ok(s) => s.to_owned(),
            Err(e) => String::from_utf8_lossy(&text_slice[..e.valid_up_to()]).into_owned(),
        };
        let dims = crate::svg_preview::parse_svg_dims(&text);
        return PreviewData::Svg {
            rgba,
            dims,
            text,
            truncated,
            render_error,
        };
    }

    if is_image_ext {
        let mut buf = Vec::new();
        let cap = MAX_IMAGE_PREVIEW_BYTES + 1;
        if let Err(e) = zf.take(cap).read_to_end(&mut buf) {
            return PreviewData::Unsupported {
                reason: e.to_string(),
            };
        }
        if buf.len() as u64 > MAX_IMAGE_PREVIEW_BYTES {
            return PreviewData::TooLarge {
                bytes: entry.uncompressed_size,
            };
        }
        return match image::load_from_memory(&buf) {
            Ok(im) => {
                let (w, h) = (im.width(), im.height());
                let thumb = if w > 640 || h > 480 {
                    im.thumbnail(640, 480).into_rgba8()
                } else {
                    im.into_rgba8()
                };
                PreviewData::Image {
                    rgba: thumb,
                    width: w,
                    height: h,
                }
            }
            Err(_) => PreviewData::Binary {
                kind_label: "Image file",
                bytes: entry.uncompressed_size,
            },
        };
    }

    let mut buf = Vec::with_capacity(MAX_TEXT_PREVIEW_BYTES.min(entry.uncompressed_size as usize) + 1);
    if let Err(e) = zf.take((MAX_TEXT_PREVIEW_BYTES + 1) as u64).read_to_end(&mut buf) {
        return PreviewData::Unsupported {
            reason: e.to_string(),
        };
    }
    let truncated = buf.len() > MAX_TEXT_PREVIEW_BYTES;
    if truncated {
        buf.truncate(MAX_TEXT_PREVIEW_BYTES);
    }
    if !is_probably_text(&buf) {
        return PreviewData::Binary {
            kind_label: binary_label(&entry.name),
            bytes: entry.uncompressed_size,
        };
    }
    // Trim cleanly to valid UTF-8 boundary when truncated.
    let text = match std::str::from_utf8(&buf) {
        Ok(s) => s.to_owned(),
        Err(e) => String::from_utf8_lossy(&buf[..e.valid_up_to()]).into_owned(),
    };
    let lang = Lang::from_path(Path::new(&entry.name));
    PreviewData::Text {
        text,
        lang,
        truncated,
    }
}

/// Extract one file into `temp_dir` so it can be opened inside a full FileSmith tab.
pub fn extract_single_to_temp(
    archive_path: &Path,
    entry: &ArchiveEntry,
    temp_dir: &Path,
) -> Result<PathBuf> {
    if entry.is_dir {
        return Err("Cannot open a folder as a tab.".into());
    }
    if entry.encrypted {
        return Err("This entry is password-protected.".into());
    }
    if entry.uncompressed_size > MAX_OPEN_TAB_BYTES {
        return Err("This file is too large to open in a temporary tab. Extract it instead.".into());
    }
    let zip_index = entry.zip_index.ok_or("Entry not found in archive.")?;
    let rel = safe_relative_path(&entry.path).ok_or("Unsafe archive entry path.")?;
    let target = temp_dir.join(format!("e{zip_index}")).join(rel);
    if target.is_file() {
        return Ok(target);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut archive = open_zip_reader(archive_path)?;
    let mut zf = archive.by_index(zip_index)?;
    let mtime = zf.last_modified();
    let mut out = BufWriter::with_capacity(COPY_BUF, File::create(&target)?);
    let copied = match copy_bounded(&mut zf, &mut out, MAX_OPEN_TAB_BYTES, None) {
        Ok(n) => n,
        Err(e) => {
            drop(out);
            let _ = fs::remove_file(&target);
            return Err(e.into());
        }
    };
    if copied > MAX_OPEN_TAB_BYTES {
        drop(out);
        let _ = fs::remove_file(&target);
        return Err("Extracted file exceeded safety limit.".into());
    }
    if let Err(e) = out.flush() {
        drop(out);
        let _ = fs::remove_file(&target);
        return Err(e.into());
    }
    drop(out);
    restore_mtime(&target, mtime);
    Ok(target)
}

#[derive(Clone, Debug, Default)]
pub struct ExtractReport {
    pub files: usize,
    pub bytes: u64,
    pub skipped_encrypted: usize,
    pub skipped_symlinks: usize,
    pub skipped_unsafe: usize,
    pub cancelled: bool,
}

fn copy_bounded(
    reader: &mut impl Read,
    writer: &mut impl Write,
    limit: u64,
    cancel: Option<&AtomicBool>,
) -> io::Result<u64> {
    let mut buf = vec![0u8; COPY_BUF];
    let mut total = 0u64;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Archive entry exceeded safety limit",
            ));
        }
        writer.write_all(&buf[..n])?;
    }
    Ok(total)
}

/// Extract the requested entry indices (expanding folders) into `dest_dir`.
/// Uses streaming copies with zip-slip protection and cooperative cancellation.
pub fn extract_entries(
    archive_path: &Path,
    dest_dir: &Path,
    index: &ArchiveIndex,
    selection: &[usize],
    strip_prefix: &str,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<ExtractReport> {
    let mut report = ExtractReport::default();
    fs::create_dir_all(dest_dir)?;

    // Expand selected folders into concrete zip indices without duplicates.
    let mut targets = Vec::new();
    let mut seen = HashSet::new();
    let mut dir_targets = Vec::new();
    let mut seen_dirs = HashSet::new();
    let all = selection.is_empty();
    let iter_indices: Vec<usize> = if all {
        (0..index.entries.len()).collect()
    } else {
        selection.to_vec()
    };
    for idx in iter_indices {
        let Some(entry) = index.entries.get(idx) else {
            continue;
        };
        if entry.is_dir {
            if entry.zip_index.is_some() && !entry.is_symlink && seen_dirs.insert(idx) {
                dir_targets.push(idx);
            }
            for child_idx in index.subtree_entries(&entry.path) {
                if seen.insert(child_idx) {
                    targets.push(child_idx);
                }
            }
            if !all {
                let child_prefix = format!("{}/", entry.path);
                for (c_idx, c_entry) in index.entries.iter().enumerate() {
                    if c_entry.is_dir
                        && c_entry.zip_index.is_some()
                        && !c_entry.is_symlink
                        && c_entry.path.starts_with(&child_prefix)
                        && seen_dirs.insert(c_idx)
                    {
                        dir_targets.push(c_idx);
                    }
                }
            }
        } else if seen.insert(idx) {
            targets.push(idx);
        }
    }

    let total = targets.len();
    let mut archive = open_zip_reader(archive_path)?;
    let strip_clean = strip_prefix.trim_matches('/');
    let prefix = if strip_clean.is_empty() {
        None
    } else {
        Some(format!("{strip_clean}/"))
    };

    for dir_idx in dir_targets {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        let entry = &index.entries[dir_idx];
        let rel_str = match &prefix {
            Some(p) => {
                if entry.path == strip_clean {
                    continue;
                }
                entry.path.strip_prefix(p).unwrap_or(&entry.path)
            }
            None => &entry.path,
        };
        let Some(rel) = safe_relative_path(rel_str) else {
            report.skipped_unsafe += 1;
            continue;
        };
        fs::create_dir_all(dest_dir.join(rel))?;
    }

    for (pos, entry_idx) in targets.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        let entry = &index.entries[entry_idx];
        on_progress(pos + 1, total, &entry.name);
        if entry.is_symlink {
            report.skipped_symlinks += 1;
            continue;
        }
        if entry.encrypted {
            report.skipped_encrypted += 1;
            continue;
        }
        let Some(zip_index) = entry.zip_index else {
            continue;
        };
        let rel_str = match &prefix {
            Some(p) => entry.path.strip_prefix(p).unwrap_or(&entry.name),
            None => &entry.path,
        };
        let Some(rel) = safe_relative_path(rel_str) else {
            report.skipped_unsafe += 1;
            continue;
        };
        let out_path = dest_dir.join(rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut zf = archive.by_index(zip_index)?;
        let mtime = zf.last_modified();
        let mut out = BufWriter::with_capacity(COPY_BUF, File::create(&out_path)?);
        // Allow generous headroom per file while preventing runaway decompression bombs (> 16 GiB).
        match copy_bounded(&mut zf, &mut out, MAX_EXTRACT_FILE_BYTES, Some(cancel)) {
            Ok(written) => {
                if let Err(e) = out.flush() {
                    drop(out);
                    let _ = fs::remove_file(&out_path);
                    return Err(format!("Failed to extract {}: {e}", entry.name).into());
                }
                drop(out);
                #[cfg(unix)]
                if let Some(mode) = entry.unix_mode {
                    use std::os::unix::fs::PermissionsExt;
                    // Never restore setuid/setgid/sticky bits.
                    let safe_mode = mode & 0o777;
                    if safe_mode != 0 {
                        let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(safe_mode));
                    }
                }
                restore_mtime(&out_path, mtime);
                report.files += 1;
                report.bytes = report.bytes.saturating_add(written);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                drop(out);
                let _ = fs::remove_file(&out_path);
                report.cancelled = true;
                return Ok(report);
            }
            Err(e) => {
                drop(out);
                let _ = fs::remove_file(&out_path);
                return Err(format!("Failed to extract {}: {e}", entry.name).into());
            }
        }
    }
    Ok(report)
}

#[derive(Clone, Debug)]
pub struct VerifyReport {
    pub checked: usize,
    pub skipped_encrypted: usize,
    pub errors: Vec<(String, String)>,
    pub cancelled: bool,
}

/// Stream every non-encrypted entry through `zip`'s CRC-32 verifier.
pub fn verify(
    archive_path: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<VerifyReport> {
    let mut report = VerifyReport {
        checked: 0,
        skipped_encrypted: 0,
        errors: Vec::new(),
        cancelled: false,
    };
    let mut archive = ZipArchive::new(BufReader::with_capacity(COPY_BUF, File::open(archive_path)?))?;
    let total = archive.len();
    let mut buf = vec![0u8; COPY_BUF];
    for i in 0..total {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        let name = match archive.by_index_raw(i) {
            Ok(raw) => {
                if raw.is_dir() {
                    continue;
                }
                if raw.encrypted() {
                    report.skipped_encrypted += 1;
                    continue;
                }
                raw.name().to_owned()
            }
            Err(e) => {
                report.errors.push((format!("Entry #{i}"), e.to_string()));
                continue;
            }
        };
        let short = name.rsplit('/').next().unwrap_or(&name);
        on_progress(i + 1, total, short);
        match archive.by_index(i) {
            Ok(mut zf) => loop {
                if cancel.load(Ordering::Relaxed) {
                    report.cancelled = true;
                    return Ok(report);
                }
                match zf.read(&mut buf) {
                    Ok(0) => {
                        report.checked += 1;
                        break;
                    }
                    Ok(_) => continue,
                    Err(e) => {
                        report.errors.push((name, e.to_string()));
                        break;
                    }
                }
            },
            Err(e) => {
                report.errors.push((name, e.to_string()));
            }
        }
    }
    Ok(report)
}

fn should_store_uncompressed(path: &Path) -> bool {
    matches!(
        engine::extension(path).as_str(),
        "zip" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "jpg" | "jpeg" | "png" | "webp"
            | "avif" | "heic" | "heif" | "gif" | "mp4" | "mov" | "mkv" | "webm" | "m4v" | "mp3"
            | "aac" | "m4a" | "ogg" | "opus" | "flac"
    )
}

fn apply_disk_metadata(mut opts: SimpleFileOptions, meta: &fs::Metadata) -> SimpleFileOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        opts = opts.unix_permissions(meta.permissions().mode() & 0o777);
    }
    if let Ok(mtime) = meta.modified()
        && let Some(dt) = system_time_to_dos(mtime)
    {
        opts = opts.last_modified_time(dt);
    }
    opts
}

fn dir_options_for(disk_path: &Path) -> SimpleFileOptions {
    let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    if let Ok(meta) = fs::symlink_metadata(disk_path) {
        opts = apply_disk_metadata(opts, &meta);
    } else {
        #[cfg(unix)]
        {
            opts = opts.unix_permissions(0o755);
        }
        if let Some(dt) = system_time_to_dos(SystemTime::now()) {
            opts = opts.last_modified_time(dt);
        }
    }
    opts
}

fn file_options_for(path: &Path, size: u64) -> SimpleFileOptions {
    let method = if should_store_uncompressed(path) {
        CompressionMethod::Stored
    } else {
        CompressionMethod::Deflated
    };
    let mut opts = SimpleFileOptions::default()
        .compression_method(method)
        .large_file(size >= ZIP64_THRESHOLD);
    if let Ok(meta) = fs::symlink_metadata(path) {
        opts = apply_disk_metadata(opts, &meta);
    }
    opts
}

fn append_disk_file<W: Write + io::Seek>(
    writer: &mut ZipWriter<W>,
    disk_path: &Path,
    zip_name: &str,
    opts: SimpleFileOptions,
    cancel: &AtomicBool,
) -> io::Result<u64> {
    writer.start_file(zip_name, opts)?;
    let mut src = BufReader::with_capacity(COPY_BUF, File::open(disk_path)?);
    copy_bounded(&mut src, writer, u64::MAX, Some(cancel))
}

fn open_zip_reader(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let file = File::open(path)?;
    ZipArchive::new(BufReader::with_capacity(COPY_BUF, file))
        .map_err(|e| format!("Could not read ZIP archive: {e}").into())
}

fn new_zip_writer(tmp: &tempfile::NamedTempFile) -> Result<ZipWriter<BufWriter<File>>> {
    let file = tmp.as_file().try_clone()?;
    Ok(ZipWriter::new(BufWriter::with_capacity(COPY_BUF, file)))
}

fn finish_and_persist(
    writer: ZipWriter<BufWriter<File>>,
    tmp: tempfile::NamedTempFile,
    dest_path: &Path,
    preserve_from: Option<&Path>,
) -> Result<()> {
    let mut buf = writer.finish()?;
    buf.flush()?;
    drop(buf);
    if let Some(src) = preserve_from {
        copy_file_permissions(src, tmp.path());
    } else if dest_path.exists() {
        copy_file_permissions(dest_path, tmp.path());
    } else {
        set_default_file_permissions(tmp.path());
    }
    tmp.persist(dest_path).map_err(|e| e.error)?;
    Ok(())
}

/// Read full UTF-8 text of an entry directly from the archive (bounded by `max_bytes`).
pub fn read_entry_text(archive_path: &Path, entry: &ArchiveEntry, max_bytes: usize) -> Result<String> {
    if entry.is_dir {
        return Err("Cannot copy text from a folder.".into());
    }
    if entry.encrypted {
        return Err("This entry is password-protected.".into());
    }
    let zip_index = entry.zip_index.ok_or("Entry not found in archive.")?;
    let mut archive = open_zip_reader(archive_path)?;
    let zf = archive.by_index(zip_index)?;
    let mut buf = Vec::with_capacity(entry.uncompressed_size.min(max_bytes as u64) as usize);
    zf.take((max_bytes + 1) as u64).read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(format!(
            "File is larger than {} copy limit. Extract it instead.",
            engine::format_bytes(max_bytes as u64)
        )
        .into());
    }
    if !is_probably_text(&buf) {
        return Err("This file is binary and can’t be copied as text.".into());
    }
    Ok(String::from_utf8(buf)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateMethod {
    Deflate,
    Store,
}

#[derive(Clone, Debug)]
pub struct CreateOptions {
    pub method: CreateMethod,
    /// Deflate level `0..=9` (ignored for `Store`).
    pub level: u8,
    /// Keep already-compressed media/archives uncompressed for speed and size.
    pub skip_compressed_media: bool,
    /// Force ZIP64 headers (supports files larger than 4 GiB).
    pub zip64: bool,
    pub comment: String,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            method: CreateMethod::Deflate,
            level: 6,
            skip_compressed_media: true,
            zip64: false,
            comment: String::new(),
        }
    }
}

fn create_file_options(path: &Path, size: u64, opts: &CreateOptions) -> SimpleFileOptions {
    let method = match opts.method {
        CreateMethod::Store => CompressionMethod::Stored,
        CreateMethod::Deflate if opts.skip_compressed_media && should_store_uncompressed(path) => {
            CompressionMethod::Stored
        }
        CreateMethod::Deflate => CompressionMethod::Deflated,
    };
    let mut out = SimpleFileOptions::default()
        .compression_method(method)
        .large_file(opts.zip64 || size >= ZIP64_THRESHOLD);
    if method == CompressionMethod::Deflated {
        out = out.compression_level(Some(opts.level.min(9) as i64));
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        out = apply_disk_metadata(out, &meta);
    }
    out
}

/// Check quickly whether an entry looks like a text/code file by extension (for UI affordances).
pub fn looks_like_text(name: &str) -> bool {
    let ext = engine::extension(Path::new(name));
    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "heic" | "heif" | "bmp" | "ico"
            | "tiff" | "tif" | "tga" | "qoi" | "pdf" | "mp4" | "mov" | "mkv" | "webm" | "avi"
            | "m4v" | "ogv" | "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "aac"
            | "zip" | "docx" | "xlsx" | "pptx" | "gz" | "bz2" | "xz" | "zst" | "7z" | "rar"
            | "ttf" | "otf" | "woff" | "woff2" | "exe" | "dll" | "so" | "dylib" | "wasm" | "bin"
    ) {
        return false;
    }
    Lang::from_path(Path::new(name)).is_some()
        || matches!(
            ext.as_str(),
            "md" | "markdown" | "mdown" | "mkd" | "txt" | "csv" | "tsv" | "log" | "env"
                | "gitignore" | "editorconfig" | "license" | ""
        )
}

#[cfg(unix)]
fn copy_file_permissions(from: &Path, to: &Path) {
    if let Ok(meta) = fs::metadata(from) {
        let _ = fs::set_permissions(to, meta.permissions());
    }
}

#[cfg(unix)]
fn set_default_file_permissions(to: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(to, fs::Permissions::from_mode(0o644));
}

#[cfg(not(unix))]
fn copy_file_permissions(_from: &Path, _to: &Path) {}

#[cfg(not(unix))]
fn set_default_file_permissions(_to: &Path) {}

#[derive(Clone, Debug, Default)]
pub struct CreateReport {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    pub skipped_symlinks: usize,
    pub cancelled: bool,
}

enum DiskItem {
    Dir {
        zip_path: String,
        disk_path: PathBuf,
    },
    File {
        zip_path: String,
        disk_path: PathBuf,
        size: u64,
    },
}

fn is_same_path(path: &Path, abs_target: Option<&Path>, canon_target: Option<&Path>) -> bool {
    if let Some(target) = canon_target
        && fs::canonicalize(path).ok().as_deref() == Some(target)
    {
        return true;
    }
    if let Some(target) = abs_target
        && std::path::absolute(path).ok().as_deref() == Some(target)
    {
        return true;
    }
    false
}

fn disambiguate_name(base: &str, is_dir: bool, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let (stem, ext) = if is_dir {
        (base, "")
    } else if let Some((s, _)) = base.rsplit_once('.')
        && !s.is_empty()
    {
        (s, &base[s.len()..])
    } else {
        (base, "")
    };
    for n in 2..10_000 {
        let candidate = format!("{stem}-{n}{ext}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    format!("{stem}-dup{ext}")
}

fn walk_disk_dir(
    disk_dir: &Path,
    zip_dir: &str,
    abs_self: Option<&Path>,
    canon_self: Option<&Path>,
    cancel: &AtomicBool,
    items: &mut Vec<DiskItem>,
    skipped_symlinks: &mut usize,
) -> Result<bool> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(true);
    }
    items.push(DiskItem::Dir {
        zip_path: zip_dir.to_owned(),
        disk_path: disk_dir.to_path_buf(),
    });
    let mut entries: Vec<_> = fs::read_dir(disk_dir)?.collect::<std::io::Result<_>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let path = entry.path();
        if is_same_path(&path, abs_self, canon_self) {
            continue;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            *skipped_symlinks += 1;
            continue;
        }
        let fname = entry.file_name().to_string_lossy().replace('\\', "/");
        if fname.is_empty() || fname.contains('\0') {
            continue;
        }
        let child_zip = format!("{zip_dir}/{fname}");
        if meta.is_dir() {
            if walk_disk_dir(
                &path,
                &child_zip,
                abs_self,
                canon_self,
                cancel,
                items,
                skipped_symlinks,
            )? {
                return Ok(true);
            }
        } else if meta.is_file() {
            items.push(DiskItem::File {
                zip_path: child_zip,
                disk_path: path,
                size: meta.len(),
            });
        }
    }
    Ok(false)
}

fn collect_inputs(
    inputs: &[PathBuf],
    target_prefix: &str,
    self_path: &Path,
    error_on_direct_self: bool,
    cancel: &AtomicBool,
) -> Result<(Vec<DiskItem>, usize, bool)> {
    let abs_self = std::path::absolute(self_path).ok();
    let canon_self = fs::canonicalize(self_path).ok();
    let mut items = Vec::new();
    let mut skipped_symlinks = 0usize;
    let mut used_top_names = HashSet::new();
    let mut seen_top_paths: HashSet<PathBuf> = HashSet::new();

    for path in inputs {
        if cancel.load(Ordering::Relaxed) {
            return Ok((items, skipped_symlinks, true));
        }
        if is_same_path(path, abs_self.as_deref(), canon_self.as_deref()) {
            if error_on_direct_self {
                return Err("Destination archive cannot overwrite one of its input files.".into());
            }
            continue;
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            skipped_symlinks += 1;
            continue;
        }
        if let Some(key) = fs::canonicalize(path)
            .ok()
            .or_else(|| std::path::absolute(path).ok())
            && !seen_top_paths.insert(key)
        {
            continue;
        }
        let Some(raw_name) = path.file_name().map(|s| s.to_string_lossy().replace('\\', "/"))
        else {
            continue;
        };
        if raw_name.is_empty() || raw_name.contains('\0') {
            continue;
        }
        let unique_name = disambiguate_name(&raw_name, meta.is_dir(), &mut used_top_names);
        let zip_path = if target_prefix.is_empty() {
            unique_name
        } else {
            format!("{target_prefix}{unique_name}")
        };
        if meta.is_dir() {
            if walk_disk_dir(
                path,
                &zip_path,
                abs_self.as_deref(),
                canon_self.as_deref(),
                cancel,
                &mut items,
                &mut skipped_symlinks,
            )? {
                return Ok((items, skipped_symlinks, true));
            }
        } else if meta.is_file() {
            items.push(DiskItem::File {
                zip_path,
                disk_path: path.clone(),
                size: meta.len(),
            });
        }
    }
    Ok((items, skipped_symlinks, false))
}

/// Create a brand-new ZIP archive from disk files and/or folders recursively,
/// with streaming buffered I/O, DOS timestamps, ZIP64 auto-enable, progress,
/// and cooperative cancellation.
pub fn create_archive_with_progress(
    dest_path: &Path,
    inputs: &[PathBuf],
    opts: &CreateOptions,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<CreateReport> {
    let mut report = CreateReport::default();
    let (items, skipped_symlinks, cancelled) = collect_inputs(inputs, "", dest_path, true, cancel)?;
    report.skipped_symlinks = skipped_symlinks;
    if cancelled {
        report.cancelled = true;
        return Ok(report);
    }

    let parent = dest_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = new_zip_writer(&tmp)?;
    let trimmed_comment = opts.comment.trim();
    if !trimmed_comment.is_empty() {
        if trimmed_comment.len() > u16::MAX as usize {
            return Err("Archive comment cannot exceed 65,535 bytes.".into());
        }
        writer.set_comment(trimmed_comment.to_owned());
    }

    let total = items.len();
    for (pos, item) in items.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        match item {
            DiskItem::Dir {
                zip_path,
                disk_path,
            } => {
                let short = zip_path.rsplit('/').next().unwrap_or(&zip_path);
                on_progress(pos + 1, total, short);
                let dopts = dir_options_for(&disk_path);
                writer.add_directory(format!("{zip_path}/"), dopts)?;
                report.dirs += 1;
            }
            DiskItem::File {
                zip_path,
                disk_path,
                size,
            } => {
                let short = zip_path.rsplit('/').next().unwrap_or(&zip_path);
                on_progress(pos + 1, total, short);
                let fopts = create_file_options(&disk_path, size, opts);
                match append_disk_file(&mut writer, &disk_path, &zip_path, fopts, cancel) {
                    Ok(written) => {
                        report.files += 1;
                        report.bytes = report.bytes.saturating_add(written);
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        report.cancelled = true;
                        return Ok(report);
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }

    finish_and_persist(writer, tmp, dest_path, None)?;
    Ok(report)
}

/// Create a brand-new ZIP archive from disk files/folders with explicit compression settings.
pub fn create_archive_with_options(
    dest_path: &Path,
    files: &[PathBuf],
    opts: &CreateOptions,
) -> Result<usize> {
    let cancel = AtomicBool::new(false);
    let report = create_archive_with_progress(dest_path, files, opts, &cancel, |_, _, _| {})?;
    Ok(report.files)
}

/// Create a brand-new ZIP archive from disk files/folders using default settings.
#[allow(dead_code)]
pub fn create_archive(dest_path: &Path, files: &[PathBuf]) -> Result<usize> {
    create_archive_with_options(dest_path, files, &CreateOptions::default())
}

/// Atomically add files and/or folders recursively into `target_dir` inside an existing archive.
/// Untouched entries are copied raw without decompression or recompression.
pub fn add_files_with_progress(
    archive_path: &Path,
    inputs: &[PathBuf],
    target_dir: &str,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<usize> {
    let clean_target = normalize_lookup_path(target_dir);
    let prefix = if clean_target.is_empty() {
        String::new()
    } else {
        format!("{clean_target}/")
    };
    let (items, _, cancelled) = collect_inputs(inputs, &prefix, archive_path, false, cancel)?;
    if cancelled {
        return Err("Operation cancelled.".into());
    }
    if items.is_empty() {
        return Ok(0);
    }

    let replaced_paths: HashSet<String> = items
        .iter()
        .map(|it| match it {
            DiskItem::Dir { zip_path, .. } | DiskItem::File { zip_path, .. } => zip_path.clone(),
        })
        .collect();

    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut reader = open_zip_reader(archive_path)?;
    let mut writer = new_zip_writer(&tmp)?;
    writer.set_comment(String::from_utf8_lossy(reader.comment()).into_owned());

    for i in 0..reader.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Operation cancelled.".into());
        }
        let should_skip = reader
            .by_index_raw(i)
            .ok()
            .and_then(|e| normalize_zip_path(e.name()).map(|(n, _)| n))
            .is_some_and(|n| replaced_paths.contains(&n));
        if should_skip {
            continue;
        }
        let entry = reader.by_index_raw(i)?;
        writer.raw_copy_file(entry)?;
    }

    let total = items.len();
    let mut added_files = 0usize;
    for (pos, item) in items.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Operation cancelled.".into());
        }
        match item {
            DiskItem::Dir {
                zip_path,
                disk_path,
            } => {
                let short = zip_path.rsplit('/').next().unwrap_or(&zip_path);
                on_progress(pos + 1, total, short);
                writer.add_directory(format!("{zip_path}/"), dir_options_for(&disk_path))?;
            }
            DiskItem::File {
                zip_path,
                disk_path,
                size,
            } => {
                let short = zip_path.rsplit('/').next().unwrap_or(&zip_path);
                on_progress(pos + 1, total, short);
                let opts = file_options_for(&disk_path, size);
                match append_disk_file(&mut writer, &disk_path, &zip_path, opts, cancel) {
                    Ok(_) => added_files += 1,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                        return Err("Operation cancelled.".into());
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    finish_and_persist(writer, tmp, archive_path, Some(archive_path))?;
    Ok(added_files)
}

/// Atomically add files into `target_dir` inside an existing archive.
/// Untouched entries are copied raw without decompression or recompression.
#[allow(dead_code)]
pub fn add_files(archive_path: &Path, files: &[PathBuf], target_dir: &str) -> Result<usize> {
    let cancel = AtomicBool::new(false);
    add_files_with_progress(archive_path, files, target_dir, &cancel, |_, _, _| {})
}

/// Atomically remove files/folders from an archive using `raw_copy_file`.
pub fn remove_entries(archive_path: &Path, paths_to_remove: &[String]) -> Result<usize> {
    if paths_to_remove.is_empty() {
        return Ok(0);
    }
    let exact: HashSet<&str> = paths_to_remove.iter().map(String::as_str).collect();
    let prefixes: Vec<String> = paths_to_remove.iter().map(|p| format!("{p}/")).collect();

    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut reader = open_zip_reader(archive_path)?;
    let mut writer = new_zip_writer(&tmp)?;
    writer.set_comment(String::from_utf8_lossy(reader.comment()).into_owned());

    let mut removed = 0usize;
    for i in 0..reader.len() {
        let norm = reader
            .by_index_raw(i)
            .ok()
            .and_then(|e| normalize_zip_path(e.name()).map(|(n, _)| n));
        let drop_it = norm.as_deref().is_some_and(|n| {
            exact.contains(n) || prefixes.iter().any(|p| n.starts_with(p))
        });
        if drop_it {
            removed += 1;
            continue;
        }
        let entry = reader.by_index_raw(i)?;
        writer.raw_copy_file(entry)?;
    }
    finish_and_persist(writer, tmp, archive_path, Some(archive_path))?;
    Ok(removed)
}

/// Atomically rename a file or folder subtree using `raw_copy_file_rename`
/// (zero recompression). Validates `new_path` against traversal, null bytes,
/// empty names, and collisions with unrelated entries.
pub fn rename_entry(archive_path: &Path, old_path: &str, new_path: &str) -> Result<usize> {
    let old_norm = validate_archive_path(old_path)?;
    let new_norm = validate_archive_path(new_path)?;
    if old_norm == new_norm {
        return Ok(0);
    }
    let old_prefix = format!("{old_norm}/");
    let new_prefix = format!("{new_norm}/");

    let mut reader = open_zip_reader(archive_path)?;
    let count = reader.len();
    let mut matched_any = false;
    let mut is_folder = false;
    let mut existing_files: HashSet<String> = HashSet::new();
    let mut existing_unrelated: HashSet<String> = HashSet::new();
    let mut rename_targets: Vec<String> = Vec::new();

    for i in 0..count {
        let Ok(raw) = reader.by_index_raw(i) else {
            continue;
        };
        let Some((norm, trailing_slash)) = normalize_zip_path(raw.name()) else {
            continue;
        };
        let entry_is_dir = trailing_slash || raw.is_dir();
        if norm == old_norm {
            matched_any = true;
            if entry_is_dir {
                is_folder = true;
            }
            rename_targets.push(new_norm.clone());
        } else if let Some(rest) = norm.strip_prefix(&old_prefix) {
            matched_any = true;
            is_folder = true;
            rename_targets.push(format!("{new_norm}/{rest}"));
        } else {
            if !entry_is_dir {
                existing_files.insert(norm.clone());
            }
            existing_unrelated.insert(norm);
        }
    }

    if !matched_any {
        return Err("Entry not found in archive.".into());
    }
    if is_folder && new_norm.starts_with(&old_prefix) {
        return Err("Cannot move a folder into itself.".into());
    }
    if existing_unrelated.contains(&new_norm)
        || existing_unrelated.iter().any(|p| p.starts_with(&new_prefix))
    {
        return Err("An entry already exists at that path.".into());
    }
    // Reject placing an entry beneath an existing unrelated file.
    for target in &rename_targets {
        if existing_unrelated.contains(target) {
            return Err("An entry already exists at that path.".into());
        }
        let mut ancestor = target.as_str();
        while let Some((p, _)) = ancestor.rsplit_once('/') {
            if existing_files.contains(p) {
                return Err("An existing file blocks that destination path.".into());
            }
            ancestor = p;
        }
    }

    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = new_zip_writer(&tmp)?;
    writer.set_comment(String::from_utf8_lossy(reader.comment()).into_owned());

    let mut renamed_count = 0usize;
    for i in 0..count {
        let entry = reader.by_index_raw(i)?;
        let meta = normalize_zip_path(entry.name());
        let entry_is_dir = meta.as_ref().is_some_and(|(_, slash)| *slash) || entry.is_dir();
        if let Some((norm, _)) = meta {
            let new_name = if norm == old_norm {
                Some(new_norm.clone())
            } else {
                norm.strip_prefix(&old_prefix)
                    .map(|rest| format!("{new_norm}/{rest}"))
            };
            if let Some(mut dest) = new_name {
                if entry_is_dir {
                    dest.push('/');
                }
                writer.raw_copy_file_rename(entry, &dest)?;
                renamed_count += 1;
                continue;
            }
        }
        writer.raw_copy_file(entry)?;
    }

    finish_and_persist(writer, tmp, archive_path, Some(archive_path))?;
    Ok(renamed_count)
}

/// Atomically add an explicit empty folder record (`dir_path/`) to an archive,
/// preserving untouched entries via `raw_copy_file`, comment, and permissions.
pub fn create_directory(archive_path: &Path, dir_path: &str) -> Result<()> {
    let norm = validate_archive_path(dir_path)?;
    let prefix = format!("{norm}/");
    let mut reader = open_zip_reader(archive_path)?;

    for i in 0..reader.len() {
        let Ok(raw) = reader.by_index_raw(i) else {
            continue;
        };
        let Some((existing, trailing_slash)) = normalize_zip_path(raw.name()) else {
            continue;
        };
        let entry_is_dir = trailing_slash || raw.is_dir();
        if existing == norm || existing.starts_with(&prefix) {
            return Err("A file or folder already exists at that path.".into());
        }
        if !entry_is_dir && norm.starts_with(&format!("{existing}/")) {
            return Err("An existing file blocks that folder path.".into());
        }
    }

    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = new_zip_writer(&tmp)?;
    writer.set_comment(String::from_utf8_lossy(reader.comment()).into_owned());
    for i in 0..reader.len() {
        let entry = reader.by_index_raw(i)?;
        writer.raw_copy_file(entry)?;
    }

    let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    #[cfg(unix)]
    {
        opts = opts.unix_permissions(0o755);
    }
    if let Some(dt) = system_time_to_dos(SystemTime::now()) {
        opts = opts.last_modified_time(dt);
    }
    writer.add_directory(prefix, opts)?;

    finish_and_persist(writer, tmp, archive_path, Some(archive_path))
}

/// Atomically update the ZIP archive comment using `raw_copy_file`
/// (zero recompression), preserving original file permissions.
pub fn set_archive_comment(archive_path: &Path, comment: &str) -> Result<()> {
    let trimmed = comment.trim();
    if trimmed.len() > u16::MAX as usize {
        return Err("Archive comment cannot exceed 65,535 bytes.".into());
    }
    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut reader = open_zip_reader(archive_path)?;
    let mut writer = new_zip_writer(&tmp)?;
    writer.set_comment(trimmed.to_owned());
    for i in 0..reader.len() {
        let entry = reader.by_index_raw(i)?;
        writer.raw_copy_file(entry)?;
    }
    finish_and_persist(writer, tmp, archive_path, Some(archive_path))
}

/// Generates a unique extraction folder inside `dest_dir` (e.g. `bundle/` or `bundle-2/`).
pub fn suggested_extract_dir(dest_dir: &Path, stem: &str) -> PathBuf {
    let clean = if stem.is_empty() { "extracted" } else { stem };
    let candidate = dest_dir.join(clean);
    if !candidate.exists() {
        return candidate;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() % 10000);
    for n in 2..1000 {
        let next = dest_dir.join(format!("{clean}-{n}"));
        if !next.exists() {
            return next;
        }
    }
    dest_dir.join(format!("{clean}-{stamp}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sample_zip(dir: &Path) -> PathBuf {
        let path = dir.join("sample.zip");
        let file = File::create(&path).unwrap();
        let mut w = ZipWriter::new(file);
        w.set_comment("Release bundle");
        let deflate = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        w.start_file("src/main.rs", deflate).unwrap();
        w.write_all(b"fn main() { println!(\"hello\"); }\n".repeat(40).as_slice())
            .unwrap();
        w.start_file("README.md", deflate).unwrap();
        w.write_all(b"# Hello\nThis is a sample archive.\n")
            .unwrap();
        w.start_file("assets/logo.bin", stored).unwrap();
        w.write_all(&[0u8, 1, 2, 3, 4, 5, 6, 7]).unwrap();
        w.finish().unwrap();
        path
    }

    #[test]
    fn indexes_synthesized_folders_and_stats() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());
        let idx = ArchiveIndex::read(&zip_path).unwrap();
        assert_eq!(idx.total_files, 3);
        assert_eq!(idx.total_dirs, 2); // src, assets synthesized
        assert_eq!(idx.comment, "Release bundle");
        assert!(idx.overall_savings_pct().unwrap() > 50);
        assert_eq!(idx.dir_children("").len(), 3); // src, assets, README.md
        assert_eq!(idx.stats("src").file_count, 1);
    }

    #[test]
    fn safe_relative_path_blocks_traversal() {
        assert_eq!(safe_relative_path("../evil.txt"), None);
        assert_eq!(safe_relative_path("a/../../evil.txt"), None);
        assert_eq!(safe_relative_path("/etc/passwd"), Some(PathBuf::from("etc/passwd")));
        assert_eq!(safe_relative_path("src/main.rs"), Some(PathBuf::from("src/main.rs")));
    }

    #[test]
    fn extract_verify_add_and_remove_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());
        let idx = ArchiveIndex::read(&zip_path).unwrap();

        let out = dir.path().join("out");
        let cancel = AtomicBool::new(false);
        let report = extract_entries(&zip_path, &out, &idx, &[], "", &cancel, |_, _, _| {}).unwrap();
        assert_eq!(report.files, 3);
        assert!(out.join("src/main.rs").is_file());
        assert!(out.join("README.md").is_file());

        let v = verify(&zip_path, &cancel, |_, _, _| {}).unwrap();
        assert_eq!(v.checked, 3);
        assert!(v.errors.is_empty());

        let extra = dir.path().join("extra.txt");
        fs::write(&extra, "brand new content").unwrap();
        assert_eq!(add_files(&zip_path, &[extra], "docs").unwrap(), 1);
        let idx2 = ArchiveIndex::read(&zip_path).unwrap();
        assert_eq!(idx2.total_files, 4);
        assert!(idx2.entries.iter().any(|e| e.path == "docs/extra.txt"));

        assert_eq!(remove_entries(&zip_path, &["docs".into()]).unwrap(), 1);
        let idx3 = ArchiveIndex::read(&zip_path).unwrap();
        assert_eq!(idx3.total_files, 3);
    }

    #[test]
    fn preview_handles_text_and_binary() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());
        let idx = ArchiveIndex::read(&zip_path).unwrap();
        let rs = idx.entries.iter().find(|e| e.name == "main.rs").unwrap();
        match load_preview(&zip_path, rs) {
            PreviewData::Text { text, lang, truncated } => {
                assert!(text.starts_with("fn main()"));
                assert_eq!(lang, Some(Lang::Rust));
                assert!(!truncated);
            }
            other => panic!("expected text preview, got {other:?}"),
        }
        let copied = read_entry_text(&zip_path, rs, MAX_COPY_TEXT_BYTES).unwrap();
        assert!(copied.starts_with("fn main()"));
        let bin = idx.entries.iter().find(|e| e.name == "logo.bin").unwrap();
        assert!(matches!(load_preview(&zip_path, bin), PreviewData::Binary { .. }));
        assert!(read_entry_text(&zip_path, bin, MAX_COPY_TEXT_BYTES).is_err());
    }

    #[test]
    fn create_archive_respects_method_level_and_comment() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("notes.txt");
        fs::write(&src, "hello world ".repeat(200)).unwrap();

        let stored_zip = dir.path().join("stored.zip");
        let opts_store = CreateOptions {
            method: CreateMethod::Store,
            comment: "Stored test".into(),
            ..Default::default()
        };
        assert_eq!(create_archive_with_options(&stored_zip, &[src.clone()], &opts_store).unwrap(), 1);
        let idx_store = ArchiveIndex::read(&stored_zip).unwrap();
        assert_eq!(idx_store.comment, "Stored test");
        assert_eq!(idx_store.entries[0].method, "Stored");

        let best_zip = dir.path().join("best.zip");
        let opts_best = CreateOptions {
            method: CreateMethod::Deflate,
            level: 9,
            comment: "Deflate 9".into(),
            ..Default::default()
        };
        assert_eq!(create_archive_with_options(&best_zip, &[src], &opts_best).unwrap(), 1);
        let idx_best = ArchiveIndex::read(&best_zip).unwrap();
        assert_eq!(idx_best.comment, "Deflate 9");
        assert_eq!(idx_best.entries[0].method, "Deflate");
        assert!(idx_best.entries[0].compressed_size < idx_store.entries[0].compressed_size);
    }

    #[test]
    fn recursive_create_extract_disambiguate_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("project");
        fs::create_dir_all(proj.join("src")).unwrap();
        fs::create_dir_all(proj.join("empty")).unwrap();
        fs::write(proj.join("README.md"), "top readme").unwrap();
        fs::write(proj.join("src/main.rs"), "fn main() {}\n").unwrap();

        let dup_dir = dir.path().join("other");
        fs::create_dir_all(&dup_dir).unwrap();
        fs::write(dup_dir.join("README.md"), "second readme").unwrap();

        #[cfg(unix)]
        let symlink_created = std::os::unix::fs::symlink(proj.join("README.md"), proj.join("link.md")).is_ok();
        #[cfg(not(unix))]
        let symlink_created = false;

        let dest = dir.path().join("out.zip");
        let cancel = AtomicBool::new(false);
        let mut progress_calls = 0usize;
        let report = create_archive_with_progress(
            &dest,
            &[proj.clone(), dup_dir.join("README.md")],
            &CreateOptions::default(),
            &cancel,
            |done, total, _| {
                assert!(done <= total);
                progress_calls += 1;
            },
        )
        .unwrap();
        assert!(!report.cancelled);
        assert_eq!(report.files, 3);
        assert_eq!(report.dirs, 3); // project, project/empty, project/src
        if symlink_created {
            assert_eq!(report.skipped_symlinks, 1);
        }
        assert!(progress_calls >= 6);

        let idx = ArchiveIndex::read(&dest).unwrap();
        assert!(idx.has_path("project/src/main.rs"));
        assert!(idx.has_path("project/empty"));
        assert!(idx.has_path("README.md"));
        assert!(!idx.has_path("project/link.md"));

        let extracted = dir.path().join("extracted");
        let erep = extract_entries(&dest, &extracted, &idx, &[], "", &cancel, |_, _, _| {}).unwrap();
        assert_eq!(erep.files, 3);
        assert!(extracted.join("project/src/main.rs").is_file());
        assert!(extracted.join("project/empty").is_dir());
        assert_eq!(fs::read_to_string(extracted.join("README.md")).unwrap(), "second readme");

        // Disambiguating two distinct files with identical basename from different dirs.
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("notes.txt"), "from a").unwrap();
        fs::write(b.join("notes.txt"), "from b").unwrap();
        let dup_zip = dir.path().join("dup.zip");
        let dup_rep = create_archive_with_progress(
            &dup_zip,
            &[a.join("notes.txt"), b.join("notes.txt")],
            &CreateOptions::default(),
            &cancel,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(dup_rep.files, 2);
        let dup_idx = ArchiveIndex::read(&dup_zip).unwrap();
        assert!(dup_idx.has_path("notes.txt"));
        assert!(dup_idx.has_path("notes-2.txt"));
    }

    #[test]
    fn create_archive_skips_self_inside_folder_and_supports_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("bag");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("one.txt"), "one").unwrap();
        let self_zip = root.join("archive.zip");
        fs::write(&self_zip, "existing").unwrap();

        let cancel = AtomicBool::new(false);
        let report = create_archive_with_progress(
            &self_zip,
            &[root.clone()],
            &CreateOptions::default(),
            &cancel,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(report.files, 1);
        let idx = ArchiveIndex::read(&self_zip).unwrap();
        assert!(idx.has_path("bag/one.txt"));
        assert!(!idx.has_path("bag/archive.zip"));

        // Direct self overwrite is rejected.
        assert!(create_archive_with_progress(
            &self_zip,
            &[self_zip.clone()],
            &CreateOptions::default(),
            &cancel,
            |_, _, _| {},
        )
        .is_err());

        // Pre-cancelled create leaves destination untouched.
        let untouched = dir.path().join("never.zip");
        let pre_cancel = AtomicBool::new(true);
        let crep = create_archive_with_progress(
            &untouched,
            &[root],
            &CreateOptions::default(),
            &pre_cancel,
            |_, _, _| {},
        )
        .unwrap();
        assert!(crep.cancelled);
        assert!(!untouched.exists());
    }

    #[test]
    fn rename_entry_file_folder_collision_and_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());

        // File rename
        assert_eq!(rename_entry(&zip_path, "README.md", "docs/GUIDE.md").unwrap(), 1);
        let idx = ArchiveIndex::read(&zip_path).unwrap();
        assert!(!idx.has_path("README.md"));
        assert!(idx.has_path("docs/GUIDE.md"));
        assert_eq!(idx.comment, "Release bundle");

        // Folder rename (synthesized subtree)
        assert_eq!(rename_entry(&zip_path, "src", "engine").unwrap(), 1);
        let idx2 = ArchiveIndex::read(&zip_path).unwrap();
        assert!(!idx2.has_path("src/main.rs"));
        assert!(idx2.has_path("engine/main.rs"));

        // Collision checks
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "engine/main.rs").is_err());
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "engine").is_err());
        assert!(rename_entry(&zip_path, "engine", "engine/sub").is_err());
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "engine/main.rs/child.txt").is_err());

        // Validation / traversal rejection
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "../evil.md").is_err());
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "bad\0name.md").is_err());
        assert!(rename_entry(&zip_path, "docs/GUIDE.md", "").is_err());
        assert!(rename_entry(&zip_path, "docs/missing.md", "x.md").is_err());
        assert_eq!(rename_entry(&zip_path, "docs/GUIDE.md", "docs/GUIDE.md").unwrap(), 0);
    }

    #[test]
    fn create_directory_and_comment_preserve_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&zip_path, fs::Permissions::from_mode(0o640)).unwrap();
        }

        create_directory(&zip_path, "empty/nested").unwrap();
        let idx = ArchiveIndex::read(&zip_path).unwrap();
        assert!(idx.has_path("empty/nested"));
        assert!(idx.entries[idx.find_entry("empty/nested").unwrap()].is_dir);
        assert!(idx.entries[idx.find_entry("empty/nested").unwrap()].zip_index.is_some());

        // Duplicate dir and file collision fail cleanly.
        assert!(create_directory(&zip_path, "empty/nested").is_err());
        assert!(create_directory(&zip_path, "README.md").is_err());
        assert!(create_directory(&zip_path, "README.md/sub").is_err());
        assert!(create_directory(&zip_path, "../escape").is_err());

        set_archive_comment(&zip_path, "Updated archive comment").unwrap();
        let idx2 = ArchiveIndex::read(&zip_path).unwrap();
        assert_eq!(idx2.comment, "Updated archive comment");
        assert_eq!(idx2.total_files, 3);
        assert!(idx2.has_path("empty/nested"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&zip_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o640);
        }

        // Rename explicit empty folder preserves trailing slash / dir status.
        assert_eq!(rename_entry(&zip_path, "empty", "blank").unwrap(), 1);
        let idx3 = ArchiveIndex::read(&zip_path).unwrap();
        assert!(!idx3.has_path("empty/nested"));
        let renamed_idx = idx3.find_entry("blank/nested").unwrap();
        assert!(idx3.entries[renamed_idx].is_dir);
        assert_eq!(idx3.comment, "Updated archive comment");
    }

    #[test]
    fn add_files_with_progress_skips_self_walks_dirs_and_cancels() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = make_sample_zip(dir.path());
        let sub = dir.path().join("bundle");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("a.txt"), "alpha").unwrap();
        fs::write(sub.join("b.txt"), "beta").unwrap();

        let cancel = AtomicBool::new(false);
        let added = add_files_with_progress(
            &zip_path,
            &[zip_path.clone(), sub.clone()],
            "extra",
            &cancel,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(added, 2);
        let idx = ArchiveIndex::read(&zip_path).unwrap();
        assert_eq!(idx.comment, "Release bundle");
        assert!(idx.has_path("extra/bundle/a.txt"));
        assert!(idx.has_path("extra/bundle/b.txt"));
        assert!(!idx.has_path("extra/sample.zip"));

        // Pre-cancelled add leaves archive intact.
        let pre_cancel = AtomicBool::new(true);
        assert!(add_files_with_progress(&zip_path, &[sub], "more", &pre_cancel, |_, _, _| {}).is_err());
        let idx2 = ArchiveIndex::read(&zip_path).unwrap();
        assert!(!idx2.has_path("more/bundle/a.txt"));
    }

    #[test]
    fn matches_query_supports_all_filter_types() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("query.zip");
        let file = File::create(&zip_path).unwrap();
        let mut w = ZipWriter::new(file);
        let deflate = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        w.start_file("src/main.rs", deflate).unwrap();
        w.write_all(&vec![b'a'; 2_500]).unwrap();
        w.start_file("media/photo.png", stored).unwrap();
        w.write_all(&vec![0u8; 1_200_000]).unwrap();
        w.start_file("docs/manual.pdf", deflate).unwrap();
        w.write_all(b"%PDF-1.4\n").unwrap();
        w.start_file("audio/clip.mp3", stored).unwrap();
        w.write_all(b"ID3").unwrap();
        w.start_file("video/demo.mp4", stored).unwrap();
        w.write_all(b"ftyp").unwrap();
        w.start_file("pkg/old.tar.gz", stored).unwrap();
        w.write_all(b"\x1f\x8b").unwrap();
        w.finish().unwrap();

        let idx = ArchiveIndex::read(&zip_path).unwrap();
        let rs = idx.find_entry("src/main.rs").unwrap();
        let png = idx.find_entry("media/photo.png").unwrap();
        let pdf = idx.find_entry("docs/manual.pdf").unwrap();
        let mp3 = idx.find_entry("audio/clip.mp3").unwrap();
        let mp4 = idx.find_entry("video/demo.mp4").unwrap();
        let gz = idx.find_entry("pkg/old.tar.gz").unwrap();
        let media_dir = idx.find_entry("media").unwrap();

        assert!(idx.matches_query(rs, ""));
        assert!(idx.matches_query(rs, "src main"));
        assert!(!idx.matches_query(rs, "src other"));
        assert!(idx.matches_query(rs, "ext:rs"));
        assert!(idx.matches_query(rs, "ext:.RS,toml"));
        assert!(!idx.matches_query(png, "ext:rs"));
        assert!(idx.matches_query(png, "ext:jpg,webp,png"));

        assert!(idx.matches_query(png, "type:image"));
        assert!(idx.matches_query(mp4, "type:video"));
        assert!(idx.matches_query(mp3, "type:audio"));
        assert!(idx.matches_query(pdf, "type:doc"));
        assert!(idx.matches_query(pdf, "type:pdf"));
        assert!(idx.matches_query(rs, "type:code"));
        assert!(idx.matches_query(rs, "type:text"));
        assert!(idx.matches_query(gz, "type:archive"));
        assert!(idx.matches_query(media_dir, "type:dir"));
        assert!(idx.matches_query(media_dir, "type:folder"));

        assert!(idx.matches_query(png, ">1mb"));
        assert!(idx.matches_query(png, ">=1.2mb"));
        assert!(!idx.matches_query(rs, ">1mb"));
        assert!(idx.matches_query(rs, ">=2.5kb <10kb"));
        assert!(idx.matches_query(media_dir, ">1mb")); // recursive folder size
        assert!(idx.matches_query(gz, "<=2b"));

        assert!(idx.matches_query(media_dir, "is:dir"));
        assert!(idx.matches_query(rs, "is:file"));
        assert!(idx.matches_query(rs, "is:deflate"));
        assert!(idx.matches_query(png, "is:stored"));
        assert!(!idx.matches_query(rs, "is:encrypted"));
    }

    #[test]
    fn dos_timestamp_round_trip() {
        let cases = [
            (1980, 1, 1, 0, 0, 0),
            (2000, 2, 29, 12, 34, 56),
            (2026, 7, 4, 23, 59, 58),
            (2107, 12, 31, 23, 59, 58),
        ];
        for (y, m, d, hh, mm, ss) in cases {
            let secs = days_from_civil(y, m, d) * 86_400 + (hh * 3600 + mm * 60 + ss) as i64;
            let st = UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
            let dt = system_time_to_dos(st).unwrap();
            assert_eq!(dt.year(), y as u16);
            assert_eq!(dt.month(), m as u8);
            assert_eq!(dt.day(), d as u8);
            assert_eq!(dt.hour(), hh as u8);
            assert_eq!(dt.minute(), mm as u8);
            assert_eq!(dt.second(), ss as u8);
            assert_eq!(dos_to_unix_secs(dt), Some(secs));
        }

        // Real archive write + extract round-trip preserves mtime (2s DOS precision).
        #[cfg(target_os = "linux")]
        {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("dated.txt");
            fs::write(&src, "time capsule").unwrap();
            let target_secs = days_from_civil(2023, 11, 15) * 86_400 + 10 * 3600 + 20 * 60 + 30;
            let c_src = std::ffi::CString::new(src.to_str().unwrap()).unwrap();
            let times = [
                libc::timespec { tv_sec: 0, tv_nsec: libc::UTIME_OMIT },
                libc::timespec { tv_sec: target_secs as libc::time_t, tv_nsec: 0 },
            ];
            unsafe {
                assert_eq!(libc::utimensat(libc::AT_FDCWD, c_src.as_ptr(), times.as_ptr(), 0), 0);
            }

            let zip_path = dir.path().join("dated.zip");
            let cancel = AtomicBool::new(false);
            create_archive_with_progress(&zip_path, &[src], &CreateOptions::default(), &cancel, |_, _, _| {}).unwrap();
            let idx = ArchiveIndex::read(&zip_path).unwrap();
            let out_dir = dir.path().join("out");
            extract_entries(&zip_path, &out_dir, &idx, &[], "", &cancel, |_, _, _| {}).unwrap();
            let got = fs::metadata(out_dir.join("dated.txt"))
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            assert_eq!(got, target_secs);
        }
    }
}
