//! Linux releases carry a ZIP after the ELF so even binary-only OTA clients
//! receive every library and helper. Development builds use system packages.
use crate::engine::Result;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, BufReader, Seek, SeekFrom},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

pub fn file(name: &str) -> PathBuf {
    DIRECTORY
        .get()
        .map_or_else(|| name.into(), |dir| dir.join(name))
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
        unsafe { env::set_var("FONTCONFIG_FILE", dir.join("fonts.conf")) };
    }
    DIRECTORY.set(dir).unwrap();
    Ok(())
}

fn unpack(exe: &Path, root: &Path, digest: &str, index: &str) -> Result<PathBuf> {
    let dir = root.join(digest);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err("Invalid runtime directory".into());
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
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
            if io::copy(&mut entry, &mut tmp)? != entry.size() {
                return Err("Incomplete runtime file".into());
            }
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(mode))?;
            tmp.persist(path)?;
        }
    }
    Ok(dir)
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
        dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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
        let tool = load(&hash).unwrap().join("ffmpeg");
        fs::write(&tool, b"short").unwrap();
        load(&hash).unwrap();
        // A complete cache must work without reading the archive at all.
        unpack(Path::new("/not-a-file"), tmp.path(), &hash, index).unwrap();
        assert_eq!(fs::read(&tool).unwrap(), b"contents");
        assert_eq!(tool.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }
}
