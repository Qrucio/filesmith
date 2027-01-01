//! Linux releases carry a ZIP after the ELF so even binary-only OTA clients
//! receive every library and helper. Development builds use system packages.
use crate::{engine::Result, staging};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, BufReader, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

struct Cache {
    path: PathBuf,
    // Hold a shared lock until exit, including while libraries are loaded lazily.
    _lease: fs::File,
}

static DIRECTORY: OnceLock<Cache> = OnceLock::new();
const INDEX: &str = ".filesmith-index.json";
// The first public bundled release predates cache indexes and locks.
const V013_EXE_BYTES: u64 = 191_428_833;
const V013: &str = "d11470aa382bdef718bb68474acccc0dc3b55b510c0fdaa6e2bae4cc2bf01288";

fn open_dir(path: &Path) -> io::Result<fs::File> {
    fs::File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

pub fn cleanup() {
    if let Some(cache) = DIRECTORY.get() {
        staging::cleanup(&cache.path);
        prune(&cache.path);
    }
}

fn prune(current: &Path) {
    let Some(root) = current.parent() else { return };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(hash) = name.to_str() else { continue };
        if path == current
            || hash.len() != 64
            || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            continue;
        }
        let Ok(lease) = open_dir(&path) else { continue };
        if lease.try_lock().is_err() || !staging::same_file(&lease, &path) {
            continue;
        }
        // Never recursively delete a cache. Remove only files from its own
        // inventory, leaving unexpected entries and symlinks untouched.
        let _ = remove_obsolete(&path, hash);
    }
}

fn remove_obsolete(dir: &Path, hash: &str) -> Result<()> {
    let marker = dir.join(INDEX);
    let inventory = if hash == V013 {
        // v0.1.3 took no lease. Defer if any running executable matches
        // that published binary's size, even if it was renamed or replaced.
        if fs::read_dir("/proc")?.flatten().any(|entry| {
            entry
                .file_name()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
                && fs::metadata(entry.path().join("exe")).is_ok_and(|m| m.len() == V013_EXE_BYTES)
        }) {
            return Ok(());
        }
        include_str!("../runtime-v0.1.3.json").to_owned()
    } else {
        let meta = marker.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Ok(());
        }
        fs::read_to_string(&marker)?
    };
    let files: Vec<(&str, u64, bool)> = serde_json::from_str(&inventory)?;
    staging::cleanup(dir);
    for (name, size, _) in files {
        if name.is_empty() || name.contains('/') || matches!(name, "." | "..") {
            continue;
        }
        let file = dir.join(name);
        if file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size)
        {
            fs::remove_file(file)?;
        }
    }
    if marker.symlink_metadata().is_ok_and(|m| m.is_file()) {
        fs::remove_file(marker)?;
    }
    fs::remove_dir(dir)?;
    Ok(())
}

pub fn file(name: &str) -> PathBuf {
    DIRECTORY
        .get()
        .map_or_else(|| name.into(), |cache| cache.path.join(name))
}

pub fn init() -> Result<()> {
    let Some(digest) = option_env!("FILESMITH_RUNTIME_SHA256") else {
        return Ok(());
    };
    let root = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
        .ok_or("No cache directory available")?
        .join("filesmith/runtime");
    let index = option_env!("FILESMITH_RUNTIME_INDEX").ok_or("Missing runtime index")?;
    let dir = unpack(Path::new("/proc/self/exe"), &root, digest, index)?;
    if env::var_os("FONTCONFIG_FILE").is_none() && !Path::new("/etc/fonts/fonts.conf").exists() {
        // SAFETY: main calls init before Rune and before any threads are started.
        unsafe { env::set_var("FONTCONFIG_FILE", dir.path.join("fonts.conf")) };
    }
    let _ = DIRECTORY.set(dir);
    Ok(())
}

fn unpack(exe: &Path, root: &Path, digest: &str, index: &str) -> Result<Cache> {
    let dir = root.join(digest);
    let mut attempts = 0;
    let lease = loop {
        attempts += 1;
        if attempts > 3 {
            return Err("Runtime directory changed during preparation".into());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let lease = match open_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        lease.lock_shared()?;
        // A cleaner might have removed the directory before we got the lock.
        if staging::same_file(&lease, &dir) {
            break lease;
        }
    };
    let marker = dir.join(INDEX);
    if !marker.try_exists()? {
        let mut tmp = staging::create(&dir)?;
        tmp.write_all(index.as_bytes())?;
        tmp.persist(marker)?;
    }
    // Crash recovery and concurrent launches: only publish complete files, and
    // never truncate a shared library another process might already have mapped.
    let index: Vec<(&str, u64, bool)> = serde_json::from_str(index)?;
    if index.is_empty() {
        return Err("Incomplete runtime index".into());
    }
    let mut missing = Vec::new();
    for (name, size, executable) in index {
        if name.is_empty() || name.contains('/') || matches!(name, "." | "..") {
            return Err("Unexpected runtime archive entry".into());
        }
        let path = dir.join(name);
        let mode = if executable { 0o700 } else { 0o600 };
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == size && m.permissions().mode() & 0o777 == mode)
        {
            missing.push((name, path, mode));
        }
    }
    if !missing.is_empty() {
        let zip = zip::ZipArchive::new(BufReader::new(fs::File::open(exe)?))?;
        let offset = zip.offset();
        let mut reader = zip.into_inner();
        reader.seek(SeekFrom::Start(offset))?;
        let mut hash = Sha256::new();
        io::copy(&mut reader, &mut hash)?;
        if format!("{:x}", hash.finalize()) != digest {
            return Err("Damaged FileSmith runtime archive".into());
        }
        let mut zip = zip::ZipArchive::new(reader)?;
        for (name, path, mode) in missing {
            let mut entry = zip.by_name(name)?;
            let mut tmp = staging::create(&dir)?;
            if io::copy(&mut entry, &mut tmp)? != entry.size() {
                return Err("Incomplete runtime file".into());
            }
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(mode))?;
            tmp.persist(path)?;
        }
    }
    Ok(Cache {
        path: dir,
        _lease: lease,
    })
}

pub fn check() -> Result<()> {
    use crate::{engine, media, mpv, pdf_raster, poster};
    let dir = DIRECTORY.get().ok_or("No packaged runtime")?;
    let video = engine::resolve_sample("ridge-clip.mp4")?;
    let audio = engine::resolve_sample("afterglow.flac")?;
    let pdf = engine::resolve_sample("scan-pack.pdf")?;
    mpv::check_playback(video.clone(), true)?;
    mpv::check_playback(audio.clone(), false)?;
    poster::first_frame(&video).ok_or("OpenH264 preview failed")?;
    media::waveform(&audio)?;
    let pool = pdf_raster::Renderers::default();
    pool.layout(&pdf, None).ok_or("Poppler GLib failed")?;
    let page = pool.render(&pdf, (1, 0), 306, false, 8.5 / 11.)?;
    if !page.pixels().any(|p| p[0] < 80) {
        return Err("PDF sample rendered blank".into());
    }
    engine::run(engine::command("pdftotext").arg(&pdf).arg("-"))?;
    crate::pdf::render(&pdf, (1, 0), 306)?;
    println!(
        "Video, audio, OpenH264, FFmpeg and PDF checks passed in {}",
        dir.path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_prunes_unused_managed_caches() {
        let root = tempfile::tempdir().unwrap();
        let cache = |id: &str| {
            let path = root.path().join(id.repeat(64));
            fs::create_dir(&path).unwrap();
            fs::write(path.join(INDEX), r#"[["ffmpeg",4,true]]"#).unwrap();
            fs::write(path.join("ffmpeg"), b"data").unwrap();
            path
        };
        let current = cache("a");
        let obsolete = cache("b");
        let busy = cache("c");
        let unknown = cache("d");
        fs::remove_file(unknown.join(INDEX)).unwrap();
        let locked = open_dir(&busy).unwrap();
        locked.lock_shared().unwrap();
        let other = cache("z");
        let link = root.path().join("e".repeat(64));
        std::os::unix::fs::symlink(&other, &link).unwrap();
        let mixed = cache("f");
        fs::write(mixed.join("notes.txt"), "keep").unwrap();
        let outside = root.path().join("outside");
        fs::write(&outside, b"keep").unwrap();
        fs::write(
            mixed.join(INDEX),
            r#"[["ffmpeg",4,true],["../outside",4,false],["link",4,false]]"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, mixed.join("link")).unwrap();
        prune(&current);
        assert!(!obsolete.exists());
        assert!(link.is_symlink());
        for path in [&busy, &current, &unknown, &other] {
            assert!(path.join("ffmpeg").exists());
        }
        assert!(!mixed.join("ffmpeg").exists());
        assert!(mixed.join("link").is_symlink());
        assert!(mixed.join("notes.txt").exists());
        assert!(outside.exists());
        drop(locked);
        prune(&current);
        assert!(!busy.exists());
    }

    #[test]
    fn recognizes_the_original_unmarked_release_only_by_its_exact_digest() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join(V013);
        fs::create_dir(&legacy).unwrap();
        fs::File::create(legacy.join("ffmpeg"))
            .unwrap()
            .set_len(361761)
            .unwrap();
        prune(&root.path().join("a".repeat(64)));
        assert!(!legacy.exists());
    }

    #[test]
    fn appended_runtime_repairs_partial_extraction_and_checks_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("app");
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        writer.start_file("ffmpeg", options).unwrap();
        writer.write_all(b"contents").unwrap();
        let payload = writer.finish().unwrap().into_inner();
        let hash = format!("{:x}", Sha256::digest(&payload));
        fs::write(&exe, [b"ELF prefix".as_slice(), &payload].concat()).unwrap();
        let index = r#"[["ffmpeg",8,true]]"#;
        let load = |id| unpack(&exe, tmp.path(), id, index);
        assert!(load("incorrect").is_err());
        let tool = load(&hash).unwrap().path.join("ffmpeg");
        fs::write(&tool, b"short").unwrap();
        load(&hash).unwrap();
        // A complete cache must work without reading the archive at all.
        unpack(Path::new("/not-a-file"), tmp.path(), &hash, index).unwrap();
        assert_eq!(fs::read(&tool).unwrap(), b"contents");
        assert_eq!(tool.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
}
