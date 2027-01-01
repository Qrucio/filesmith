//! Background OTA updater backed by GitHub Releases.
//!
//! Checks `latest.json` over HTTPS, verifies SHA-256 and executable headers,
//! atomically swaps the binary in place, and waits for an explicit restart.
//! Restart goes through `on_quit_request` to protect unsaved documents.
use super::*;
use reqwest::redirect;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO: &str = "Qrucio/filesmith";
const MANIFEST_URL: &str =
    "https://github.com/Qrucio/filesmith/releases/latest/download/latest.json";
const CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;
const RETRY_INTERVAL_SECS: u64 = 15 * 60;
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const STARTUP_DELAY: Duration = Duration::from_secs(8);
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 200 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 250 * 1024 * 1024;
const AUTO_CHECK_WAKE: rune::WakeKey = rune::WakeKey::new(5);
const UP_TO_DATE_WAKE: rune::WakeKey = rune::WakeKey::new(6);
const UP_TO_DATE_SECS: f64 = 2.2;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    pub platforms: BTreeMap<String, PlatformAsset>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PlatformAsset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub entry: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes_url: String,
    pub notes: Option<String>,
    pub asset: Option<PlatformAsset>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Persisted {
    #[serde(default)]
    last_check: u64,
    #[serde(default)]
    last_failure: u64,
    #[serde(default)]
    skipped_version: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Updater {
    pub phase: Phase,
    scheduled_at: Option<f64>,
    up_to_date_until: Option<f64>,
    auto_started: bool,
    background: bool,
    installed: Option<(String, PathBuf)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        release: Release,
        can_install: bool,
    },
    Downloading {
        version: String,
        percent: Option<u8>,
    },
    Installing {
        version: String,
    },
    Ready {
        version: String,
    },
    Error {
        message: String,
        release: Option<Release>,
        can_install: bool,
    },
}

impl Updater {
    fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Downloading { .. } | Phase::Installing { .. }
        )
    }

    pub fn banner_visible(&self) -> bool {
        !matches!(self.phase, Phase::Idle) && !(self.background && self.busy())
    }

    fn show_up_to_date(&mut self, tx: &mut Tx) {
        let until = tx.clock() + UP_TO_DATE_SECS;
        self.phase = Phase::UpToDate;
        self.up_to_date_until = Some(until);
        tx.wake_at_key(UP_TO_DATE_WAKE, until);
    }

    fn ready(&mut self, version: String, exe: PathBuf) {
        self.up_to_date_until = None;
        self.installed = Some((version.clone(), exe));
        self.phase = Phase::Ready { version };
    }
}

pub fn banner_height(s: &State) -> f32 {
    if !s.updater.banner_visible() || s.pending_close.is_some() {
        0.
    } else if matches!(s.updater.phase, Phase::Available { .. }) {
        62.
    } else {
        40.
    }
}

pub fn platform_key() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("linux-aarch64")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-aarch64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("macos-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some("windows-aarch64")
    } else {
        None
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn state_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let base = env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
        return Some(base.join("filesmith").join("update.json"));
    }
    #[cfg(target_os = "macos")]
    {
        let base = env::var_os("HOME").map(PathBuf::from)?;
        return Some(
            base.join("Library/Application Support/filesmith")
                .join("update.json"),
        );
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let base = env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))?;
        Some(base.join("filesmith").join("update.json"))
    }
}

fn load_persisted(path: &Path) -> Persisted {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_persisted(path: &Path, data: &Persisted) {
    let Some(dir) = path.parent() else { return };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(mut tmp) = staging::create(dir)
        && serde_json::to_writer(&mut tmp, data).is_ok()
    {
        let _ = tmp.persist(path);
    }
}

#[cfg(target_os = "linux")]
pub fn cleanup() {
    for path in [env::current_exe().ok(), state_path()]
        .into_iter()
        .flatten()
    {
        if let Some(dir) = path.parent() {
            staging::cleanup(dir);
        }
    }
    runtime::cleanup();
}

fn is_dev_binary(exe: &Path) -> bool {
    let text = exe.to_string_lossy().replace('\\', "/");
    text.contains("/target/debug/") || text.contains("/target/release/")
}

fn record_check(data: &mut Persisted, success: bool, now: u64) {
    if success {
        data.last_check = now;
        data.last_failure = 0;
    } else {
        data.last_failure = now;
    }
}

fn next_check_delay(persisted: &Persisted, now: u64) -> u64 {
    let (last, interval) = if persisted.last_failure != 0 {
        (persisted.last_failure, RETRY_INTERVAL_SECS)
    } else {
        (persisted.last_check, CHECK_INTERVAL_SECS)
    };
    if last == 0 || now < last {
        return STARTUP_DELAY.as_secs();
    }
    interval
        .saturating_sub(now - last)
        .max(STARTUP_DELAY.as_secs())
}

fn auto_checks_enabled() -> bool {
    if cfg!(feature = "dev") {
        return false;
    }
    if rune::is_headless() {
        return false;
    }
    if env::var("FILESMITH_NO_UPDATE_CHECK").is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0")
    {
        return false;
    }
    if let Ok(exe) = env::current_exe()
        && is_dev_binary(&exe)
    {
        return false;
    }
    true
}

/// Remove any leftover `.old` binary from a prior Windows in-place swap.
#[cfg(windows)]
pub fn cleanup_old_binary() {
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let old = backup_path(&exe);
    if old.exists() {
        let _ = fs::remove_file(old);
    }
}

#[cfg(windows)]
fn backup_path(exe: &Path) -> PathBuf {
    let name = exe
        .file_name()
        .map(|n| format!("{}.old", n.to_string_lossy()))
        .unwrap_or_else(|| "filesmith.old".into());
    exe.with_file_name(name)
}

fn validate_release_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw).map_err(|_| "Invalid update URL".to_string())?;
    if parsed.scheme() != "https" {
        return Err("Update URL must use HTTPS".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Update URL must not contain credentials".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "Update URL is missing a host".to_string())?
        .to_ascii_lowercase();
    let allowed = host == "github.com"
        || host == "api.github.com"
        || host == "objects.githubusercontent.com"
        || host == "release-assets.githubusercontent.com"
        || host.ends_with(".githubusercontent.com");
    if !allowed {
        return Err(format!("Untrusted update host: {host}"));
    }
    Ok(parsed)
}

fn validate_sha256(hex: &str) -> Result<String, String> {
    let normalized = hex.trim().to_ascii_lowercase();
    if normalized.len() != 64 || !normalized.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid SHA-256 checksum in update manifest".into());
    }
    Ok(normalized)
}

fn validate_entry_name(entry: &str) -> Result<&str, String> {
    if entry.is_empty() || entry.contains('/') || entry.contains('\\') {
        return Err("Invalid archive entry name".into());
    }
    let mut comps = Path::new(entry).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(entry),
        _ => Err("Invalid archive entry name".into()),
    }
}

fn parse_version(raw: &str) -> Result<Version, String> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    Version::parse(trimmed).map_err(|_| format!("Invalid version string: {raw}"))
}

fn eval_manifest(
    manifest: Manifest,
    current_raw: &str,
    platform: Option<&str>,
) -> Result<Option<Release>, String> {
    let current = parse_version(current_raw)?;
    let latest = parse_version(&manifest.version)?;
    if latest <= current {
        return Ok(None);
    }
    let version = latest.to_string();
    let notes_url = manifest
        .notes_url
        .filter(|u| validate_release_url(u).is_ok())
        .unwrap_or_else(|| format!("https://github.com/{REPO}/releases/tag/v{version}"));
    let asset = platform
        .and_then(|key| manifest.platforms.get(key))
        .cloned()
        .map(|mut a| {
            validate_release_url(&a.url)?;
            a.sha256 = validate_sha256(&a.sha256)?;
            validate_entry_name(&a.entry)?;
            if a.size == 0 || a.size > MAX_ARCHIVE_BYTES {
                return Err("Update archive size is out of bounds".into());
            }
            Ok::<_, String>(a)
        })
        .transpose()?;
    Ok(Some(Release {
        version,
        notes_url,
        notes: manifest.notes.filter(|n| !n.trim().is_empty()),
        asset,
    }))
}

fn is_dir_writable(dir: &Path) -> bool {
    tempfile::tempfile_in(dir).is_ok()
}

fn can_replace_exe() -> bool {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .is_some_and(|dir| is_dir_writable(&dir))
}

fn verify_binary_magic(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 4 {
        return Err("Downloaded executable is truncated".into());
    }
    #[cfg(target_os = "linux")]
    let ok = &bytes[..4] == b"\x7fELF";
    #[cfg(target_os = "windows")]
    let ok = &bytes[..2] == b"MZ";
    #[cfg(target_os = "macos")]
    let ok = matches!(
        &bytes[..4],
        [0xfe, 0xed, 0xfa, 0xce]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
    );
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let ok = true;
    if ok {
        Ok(())
    } else {
        Err("Downloaded file is not a valid executable for this platform".into())
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn build_client(timeout: Duration) -> Result<reqwest::Client, String> {
    let policy = redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 6 {
            return attempt.error("Too many redirects");
        }
        match validate_release_url(attempt.url().as_str()) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(err),
        }
    });
    reqwest::Client::builder()
        .user_agent(format!("filesmith-desktop/{CURRENT_VERSION}"))
        .redirect(policy)
        .connect_timeout(Duration::from_secs(8))
        .timeout(timeout)
        .build()
        .map_err(|e| format!("Could not initialize network client: {e}"))
}

// Avoid showing a truncated URL (including signed redirect parameters) in the banner.
fn network_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        return "Update request timed out".into();
    }
    if err.is_dns() {
        return "Update server DNS lookup failed".into();
    }
    if err.is_redirect() {
        return "Update redirect was rejected".into();
    }
    if err.is_connect() {
        use std::error::Error;
        if std::iter::successors(err.source(), |&e| e.source())
            .any(|e| e.to_string().to_lowercase().contains("certificate"))
        {
            return "Update TLS certificate rejected".into();
        }
        return "Cannot reach the update server".into();
    }
    "Update request failed".into()
}

async fn read_metadata<T: serde::de::DeserializeOwned>(
    mut resp: reqwest::Response,
) -> Result<T, String> {
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_MANIFEST_BYTES)
    {
        return Err("Update metadata is too large".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(network_error)? {
        if body.len() as u64 + chunk.len() as u64 > MAX_MANIFEST_BYTES {
            return Err("Update metadata is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "Invalid update metadata".into())
}

#[derive(Deserialize)]
struct GithubRelease {
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    id: u64,
    name: String,
    state: String,
}

// Only translate our own release links. The ZIP must stay pinned to the
// manifest's tag even if a new release appears before the user clicks Update.
fn api_lookup(url: &str) -> Option<(String, &str)> {
    let base = format!("https://api.github.com/repos/{REPO}/releases");
    if url == MANIFEST_URL {
        return Some((format!("{base}/latest"), "latest.json"));
    }
    let (tag, name) = url
        .strip_prefix(&format!("https://github.com/{REPO}/releases/download/"))?
        .split_once('/')?;
    parse_version(tag.strip_prefix('v')?).ok()?;
    validate_entry_name(name).ok()?;
    Some((format!("{base}/tags/{tag}"), name))
}

async fn send_request(request: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
    let resp = request.send().await.map_err(network_error)?;
    if !resp.status().is_success() {
        return Err(format!(
            "Update server returned HTTP {}",
            resp.status().as_u16()
        ));
    }
    Ok(resp)
}

async fn get_asset(client: &reqwest::Client, url: &str) -> Result<reqwest::Response, String> {
    let direct = send_request(client.get(validate_release_url(url)?)).await;
    if direct.is_ok() {
        return direct;
    }
    let Some((lookup, name)) = api_lookup(url) else {
        return direct;
    };

    // The API can reach the same uploaded asset without going through github.com.
    let metadata = send_request(client.get(lookup).timeout(CHECK_TIMEOUT)).await?;
    let release: GithubRelease = read_metadata(metadata).await?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == name && a.state == "uploaded")
        .ok_or_else(|| "Update asset is missing".to_string())?;
    send_request(
        client
            .get(format!(
                "https://api.github.com/repos/{REPO}/releases/assets/{}",
                asset.id
            ))
            .header(reqwest::header::ACCEPT, "application/octet-stream"),
    )
    .await
}

async fn fetch_manifest() -> Result<Manifest, String> {
    let client = build_client(CHECK_TIMEOUT)?;
    read_metadata(get_asset(&client, MANIFEST_URL).await?).await
}

fn extract_entry_to_temp(
    mut file: File,
    entry: &str,
    dest_dir: &Path,
) -> Result<tempfile::NamedTempFile, String> {
    file.rewind()
        .map_err(|e| format!("Could not rewind update archive: {e}"))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Could not read update archive: {e}"))?;
    let mut entry_file = zip
        .by_name(entry)
        .map_err(|_| format!("Update archive is missing {entry}"))?;
    if !entry_file.is_file() {
        return Err("Update entry is not a regular file".into());
    }
    if entry_file.size() == 0 || entry_file.size() > MAX_BINARY_BYTES {
        return Err("Update binary size is out of bounds".into());
    }
    let mut tmp = staging::create(dest_dir)
        .map_err(|e| format!("Could not create temp file in install folder: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;
    let mut header = Vec::with_capacity(4);
    loop {
        let n = entry_file
            .read(&mut buf)
            .map_err(|e| format!("Could not extract update: {e}"))?;
        if n == 0 {
            break;
        }
        written += n as u64;
        if written > MAX_BINARY_BYTES {
            return Err("Update binary exceeded size limit".into());
        }
        if header.len() < 4 {
            let take = (4 - header.len()).min(n);
            header.extend_from_slice(&buf[..take]);
        }
        tmp.write_all(&buf[..n])
            .map_err(|e| format!("Could not write update binary: {e}"))?;
    }
    verify_binary_magic(&header)?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Could not flush update binary: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(0o755);
        fs::set_permissions(tmp.path(), perms)
            .map_err(|e| format!("Could not mark update executable: {e}"))?;
    }
    Ok(tmp)
}

fn replace_executable(staged: tempfile::NamedTempFile, target: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let backup = backup_path(target);
        if backup.exists() {
            let _ = fs::remove_file(&backup);
        }
        fs::rename(target, &backup)
            .map_err(|e| format!("Could not move current executable aside: {e}"))?;
        if let Err(err) = staged.persist(target) {
            let _ = fs::rename(&backup, target);
            return Err(format!("Could not install update: {}", err.error));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        staged
            .persist(target)
            .map_err(|err| format!("Could not install update: {}", err.error))?;
        Ok(())
    }
}

async fn download_and_verify(
    asset: &PlatformAsset,
    dest_dir: &Path,
    mut on_progress: impl FnMut(Option<u8>),
) -> Result<File, String> {
    let expected_sha = validate_sha256(&asset.sha256)?;
    let client = build_client(Duration::from_secs(300))?;
    let mut resp = get_asset(&client, &asset.url).await?;
    if let Some(len) = resp.content_length()
        && len != asset.size
    {
        return Err("Download size did not match update manifest".into());
    }
    // An anonymous download is reclaimed by the OS even on a crash.
    let mut archive = tempfile::tempfile_in(dest_dir)
        .map_err(|e| format!("Could not create download file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut last_pct: Option<u8> = None;
    while let Some(chunk) = resp.chunk().await.map_err(network_error)? {
        received += chunk.len() as u64;
        if received > asset.size || received > MAX_ARCHIVE_BYTES {
            return Err("Download exceeded expected size".into());
        }
        hasher.update(&chunk);
        archive
            .write_all(&chunk)
            .map_err(|e| format!("Could not write download: {e}"))?;
        let pct = ((received.saturating_mul(100)) / asset.size.max(1)).min(100) as u8;
        if last_pct != Some(pct) {
            last_pct = Some(pct);
            on_progress(Some(pct));
        }
    }
    if received != asset.size {
        return Err("Download was incomplete".into());
    }
    let actual_sha = to_hex(&hasher.finalize());
    if actual_sha != expected_sha {
        return Err("Update checksum mismatch — download discarded".into());
    }
    archive
        .sync_all()
        .map_err(|e| format!("Could not flush download: {e}"))?;
    Ok(archive)
}

pub fn schedule_startup(s: &mut State, tx: &mut Tx) {
    if s.updater.auto_started || !auto_checks_enabled() {
        return;
    }
    s.updater.auto_started = true;
    let persisted = state_path().map(|p| load_persisted(&p)).unwrap_or_default();
    schedule(s, tx, next_check_delay(&persisted, now_unix()));
}

fn schedule(s: &mut State, tx: &mut Tx, delay: u64) {
    let when = tx.clock() + delay as f64;
    s.updater.scheduled_at = Some(when);
    tx.wake_at_key(AUTO_CHECK_WAKE, when);
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if matches!(s.updater.phase, Phase::UpToDate)
        && s.updater
            .up_to_date_until
            .is_some_and(|until| now >= until)
    {
        s.updater.up_to_date_until = None;
        s.updater.phase = Phase::Idle;
        tx.animated();
        changed = true;
    }
    if s.updater.scheduled_at.is_some_and(|when| now >= when) {
        schedule(s, tx, CHECK_INTERVAL_SECS);
        if matches!(
            s.updater.phase,
            Phase::Idle | Phase::Error { release: None, .. }
        ) && s.updater.installed.is_none()
        {
            start_check(s, false);
            return true;
        }
    }
    changed
}

pub fn start_check(s: &mut State, manual: bool) {
    if cfg!(feature = "dev") {
        if manual {
            s.message = "Auto-update is disabled in FileSmith Dev.".into();
        }
        return;
    }
    if let Some((version, _)) = &s.updater.installed {
        s.updater.phase = Phase::Ready {
            version: version.clone(),
        };
        return;
    }
    if s.updater.busy() {
        // A manual check can reveal a running task without starting a second one.
        if manual {
            s.updater.background = false;
        }
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    s.updater.background = !manual;
    s.updater.up_to_date_until = None;
    s.updater.phase = Phase::Checking;
    let auto_install = s.updater.auto_started;
    let spawned = std::thread::Builder::new()
        .name("update check".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("Could not start update checker: {e}"))
                .and_then(|rt| rt.block_on(fetch_manifest()))
                .and_then(|m| eval_manifest(m, CURRENT_VERSION, platform_key()));
            let path = state_path();
            let mut data = path.as_deref().map(load_persisted).unwrap_or_default();
            let now = now_unix();
            let can_install = matches!(&result, Ok(Some(r)) if r.asset.is_some()) && can_replace_exe();
            let skipped = !manual && matches!(&result, Ok(Some(r)) if data.skipped_version.as_ref() == Some(&r.version));
            let download = auto_install && can_install && !skipped;
            // Until replacement succeeds, an interrupted download should use
            // the short retry interval, even if the app exits mid-transfer.
            record_check(&mut data, result.is_ok() && !download, now);
            if let Some(path) = path {
                save_persisted(&path, &data);
            }
            let delay = next_check_delay(&data, now);
            handle.update(move |s: &mut State, tx: &mut Tx| {
                if s.updater.auto_started {
                    schedule(s, tx, delay);
                }
                let manual = !s.updater.background;
                s.updater.phase = Phase::Idle;
                match result {
                    Ok(Some(release)) => {
                        if skipped && !manual {
                            return;
                        }
                        if download {
                            start_install(s, release, tx);
                        } else {
                            // Read-only installs, unsupported platforms and manual
                            // checks with automatic updates disabled retain the offer.
                            s.updater.phase = Phase::Available { release, can_install };
                            tx.animated();
                        }
                    }
                    Ok(None) => {
                        if manual {
                            s.updater.show_up_to_date(tx);
                            tx.animated();
                        }
                    }
                    Err(message) => {
                        if manual {
                            s.updater.phase = Phase::Error {
                                message,
                                release: None,
                                can_install: false,
                            };
                            tx.animated();
                        }
                    }
                }
            });
        });
    if spawned.is_err() {
        s.updater.phase = Phase::Idle;
        if manual {
            s.updater.phase = Phase::Error {
                message: "Could not start update check".into(),
                release: None,
                can_install: false,
            };
        }
    }
}

fn install_failed(s: &mut State, tx: &mut Tx, release: Release, message: String) {
    if s.updater.background {
        s.updater.phase = Phase::Idle;
        schedule(s, tx, RETRY_INTERVAL_SECS);
    } else {
        s.updater.phase = Phase::Error {
            message,
            release: Some(release),
            can_install: true,
        };
        tx.animated();
    }
}

fn start_install(s: &mut State, release: Release, tx: &mut Tx) {
    if s.updater.busy() || s.updater.installed.is_some() {
        return;
    }
    let Some(asset) = release.asset.clone() else {
        s.updater.phase = Phase::Available {
            release,
            can_install: false,
        };
        return;
    };
    let Ok(exe) = env::current_exe().and_then(fs::canonicalize) else {
        install_failed(s, tx, release, "Could not locate current executable".into());
        return;
    };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else {
        install_failed(s, tx, release, "Could not locate install directory".into());
        return;
    };
    let Some(handle) = s.handle.clone() else {
        return;
    };
    s.updater.phase = Phase::Downloading {
        version: release.version.clone(),
        percent: Some(0),
    };
    let thread_release = release.clone();
    let spawned = std::thread::Builder::new()
        .name("update download".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("Could not start downloader: {e}"));
            let archive = rt.and_then(|rt| {
                rt.block_on(download_and_verify(&asset, &dir, |pct| {
                    handle.update(move |s: &mut State, tx: &mut Tx| {
                        if let Phase::Downloading { percent, .. } = &mut s.updater.phase {
                            *percent = pct;
                        }
                        if s.updater.background {
                            tx.live_only();
                        }
                    });
                }))
            });
            let result = archive.and_then(|archive| {
                let version = thread_release.version.clone();
                handle.update(move |s: &mut State, tx: &mut Tx| {
                    s.updater.phase = Phase::Installing { version };
                    if s.updater.background {
                        tx.live_only();
                    } else {
                        tx.animated();
                    }
                });
                let staged = extract_entry_to_temp(archive, &asset.entry, &dir)?;
                // An external installer may have replaced the app during the download.
                #[cfg(target_os = "linux")]
                if !File::open("/proc/self/exe")
                    .is_ok_and(|running| staging::same_file(&running, &exe))
                {
                    return Err("FileSmith changed on disk. Restart and check again.".into());
                }
                replace_executable(staged, &exe)
            });
            if let Some(path) = state_path() {
                let mut data = load_persisted(&path);
                record_check(&mut data, result.is_ok(), now_unix());
                save_persisted(&path, &data);
            }
            handle.update(move |s: &mut State, tx: &mut Tx| match result {
                Ok(()) => {
                    // Only the Restart button may request a quit.
                    s.updater.ready(thread_release.version, exe);
                    tx.animated();
                }
                Err(message) => install_failed(s, tx, thread_release, message),
            });
        });
    if spawned.is_err() {
        install_failed(s, tx, release, "Could not start update download".into());
    }
}

// Linux appends " (deleted)" to /proc/self/exe after an atomic replacement.
// Launch the saved path only after the normal unsaved-document check succeeds.
#[cfg(target_os = "linux")]
fn restart(s: &mut State, _: &mut Tx) {
    let (Some(handle), Some((_, exe))) = (s.handle.clone(), s.updater.installed.clone()) else {
        return;
    };
    let app = handle.clone();
    handle.request_quit_then(rune::QuitReason::Update, move |approved| {
        if !approved {
            return;
        }
        match std::process::Command::new(exe)
            .env("RUNE_RELAUNCH_AFTER", std::process::id().to_string())
            .env_remove("RUNE_INSTANCE_HANDED")
            .spawn()
        {
            Ok(_) => app.quit(),
            Err(e) => {
                app.cancel_quit();
                app.update(move |s: &mut State, _: &mut Tx| {
                    s.message = format!("Could not restart FileSmith: {e}");
                });
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn restart(_: &mut State, tx: &mut Tx) {
    tx.request_relaunch_with_reason(rune::QuitReason::Update);
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    // Later snoozes this prompt, without opting out of the release.
    s.updater.up_to_date_until = None;
    s.updater.phase = Phase::Idle;
    tx.animated();
}

fn phase_transition(el: El) -> El {
    el.transition(rune::Transition::opacity())
        .transition_motion(ui::ease(0.14), ui::ease(0.09))
}

fn offer_inner(s: &State, t: &Theme, release: &Release, can_install: bool) -> El {
    let version = &release.version;
    let details = match &release.asset {
        Some(asset) => format!("v{version}  ·  {:.0} MB", asset.size as f64 / 1_000_000.),
        None => format!("v{version}"),
    };
    let url = release.notes_url.clone();
    let update = release.clone();
    let action = if can_install {
        "Download update"
    } else {
        "Get update"
    };
    phase_transition(
        row()
            .key("update-phase-available")
            .w_full()
            .h_full()
            .pl(14.)
            .pr(10.)
            .gap(9.)
            .center_y(),
    )
    .child(t.icon(&s.icons.rotate_cw, 17., t.accent))
    .child(
        col()
            .key("update-notes")
            .role("button")
            .label(format!("Release notes for FileSmith v{version}"))
            .help("View release notes")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .grow(1.)
            .gap(3.)
            .child(t.label("Update available", 13., 600., t.ink))
            .child(t.label(details, 12., 400., t.muted).truncate_middle())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if let Err(err) = tx.open_url(&url) {
                    s.message = format!("Could not open link: {err}");
                }
            }),
    )
    .child(
        row()
            .key("update-later")
            .role("button")
            .label("Remind me later")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .px(8.)
            .h(30.)
            .center()
            .radius(7.)
            .hover(t.hover)
            .child(t.label("Later", 12.5, 500., t.muted))
            .on_press(dismiss),
    )
    .child(
        row()
            .key("update-install")
            .role("button")
            .label(action)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .px(11.)
            .h(32.)
            .center()
            .radius(7.)
            .fill(t.action_bg)
            .hover(t.action_hover)
            .child(t.label(action, 12.5, 600., t.action_ink))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if can_install {
                    s.updater.background = false;
                    start_install(s, update.clone(), tx);
                } else if let Err(err) = tx.open_url(&update.notes_url) {
                    s.message = format!("Could not open link: {err}");
                }
            }),
    )
}

pub fn view(s: &State, t: &Theme, w: f32, bottom: f32) -> Option<El> {
    if !s.updater.banner_visible() || s.pending_close.is_some() {
        return None;
    }
    let max_w = (w - 32.).clamp(240., 460.);
    let (card_w, card_h, radius, inner) = match &s.updater.phase {
        Phase::Idle => return None,
        Phase::Available {
            release,
            can_install,
        } => {
            let width = 392_f32.min((w - 32.).max(240.));
            (width, 62., 12., offer_inner(s, t, release, *can_install))
        }
        Phase::Checking => {
            let label = "Checking for updates…";
            let width =
                (12. + 14. + 8. + ui::measure_text(label, ui::sans(13., 500.)).ceil() + 12. + 2.)
                    .min(max_w);
            let inner = phase_transition(
                row()
                    .key("update-phase-checking")
                    .w_full()
                    .h_full()
                    .px(12.)
                    .gap(8.)
                    .center_y(),
            )
            .child(t.icon(&s.icons.history, 14., t.soft))
            .child(t.label(label, 13., 500., t.muted));
            (width, 40., 10., inner)
        }
        Phase::UpToDate => {
            let label = format!("Up to date (v{CURRENT_VERSION})");
            let width =
                (12. + 15. + 8. + ui::measure_text(&label, ui::sans(13., 500.)).ceil() + 12. + 2.)
                    .min(max_w);
            let inner = phase_transition(
                row()
                    .key("update-phase-up-to-date")
                    .w_full()
                    .h_full()
                    .px(12.)
                    .gap(8.)
                    .center_y(),
            )
            .child(t.icon(&s.icons.check, 15., t.good))
            .child(t.label(label, 13., 500., t.ink));
            (width, 40., 10., inner)
        }
        Phase::Downloading { version, percent } => {
            let pct = percent.unwrap_or(0);
            let bar_w = 64.;
            let fill_w = (bar_w * (pct as f32 / 100.)).round().max(2.);
            let label = format!("Downloading v{version}… {pct}%");
            let measure_label = format!("Downloading v{version}… 100%");
            let width = (12.
                + ui::measure_text(&measure_label, ui::sans(13., 500.).features("'tnum' 1")).ceil()
                + 8.
                + bar_w
                + 12.
                + 2.)
            .min(max_w);
            let inner = phase_transition(
                row()
                    .key("update-phase-downloading")
                    .w_full()
                    .h_full()
                    .px(12.)
                    .gap(8.)
                    .center_y(),
            )
            .child(t.number(label, t.ink).grow(1.))
            .child(
                el().size(bar_w, 5.)
                    .radius(3.)
                    .fill(t.field)
                    .child(el().size(fill_w, 5.).radius(3.).fill(t.accent)),
            );
            (width, 40., 10., inner)
        }
        Phase::Installing { version } => {
            let label = format!("Installing v{version}…");
            let width =
                (12. + ui::measure_text(&label, ui::sans(13., 500.)).ceil() + 12. + 2.).min(max_w);
            let inner = phase_transition(
                row()
                    .key("update-phase-installing")
                    .w_full()
                    .h_full()
                    .px(12.)
                    .center_y(),
            )
            .child(t.label(label, 13., 500., t.ink));
            (width, 40., 10., inner)
        }
        Phase::Ready { version } => {
            let label = format!("v{version} ready");
            let btn_label = "Restart to update";
            let btn_w = ui::measure_text(btn_label, ui::sans(12.5, 600.)).ceil() + 20.;
            let width = (12.
                + 15.
                + 8.
                + ui::measure_text(&label, ui::sans(13., 500.)).ceil()
                + 8.
                + btn_w
                + 8.
                + 26.
                + 6.
                + 2.)
            .min(max_w);
            let inner = phase_transition(
                row()
                    .key("update-phase-ready")
                    .w_full()
                    .h_full()
                    .pl(12.)
                    .pr(6.)
                    .gap(8.)
                    .center_y(),
            )
            .child(t.icon(&s.icons.check, 15., t.good))
            .child(t.label(label, 13., 500., t.ink))
            .child(
                row()
                    .key("update-restart")
                    .role("button")
                    .label(btn_label)
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .px(10.)
                    .h(28.)
                    .center()
                    .radius(6.)
                    .fill(t.action_bg)
                    .hover(t.action_hover)
                    .child(t.label(btn_label, 12.5, 600., t.action_ink))
                    .on_press(restart),
            )
            .child(
                t.icon_btn("update-later", "Restart later", &s.icons.x, false)
                    .size(26., 26.)
                    .on_press(dismiss),
            );
            (width, 40., 10., inner)
        }
        Phase::Error {
            message,
            release,
            can_install,
        } => {
            let show_retry = release.is_none() || *can_install;
            let retry_w = if show_retry {
                8. + ui::measure_text("Retry", ui::sans(12.5, 600.)).ceil() + 16.
            } else {
                0.
            };
            let chrome_w = 12. + retry_w + 8. + 26. + 6. + 2.;
            let max_msg_w = (max_w.min(360.) - chrome_w).max(80.);
            let msg_w = ui::measure_text(message, ui::sans(12.5, 500.))
                .ceil()
                .min(max_msg_w);
            let width = (chrome_w + msg_w).min(max_w);
            let mut inner = phase_transition(
                row()
                    .key("update-phase-error")
                    .w_full()
                    .h_full()
                    .pl(12.)
                    .pr(6.)
                    .gap(8.)
                    .center_y(),
            )
            .child(
                t.label(message, 12.5, 500., t.bad)
                    .max_w(max_msg_w)
                    .truncate_middle()
                    .grow(1.),
            );
            if show_retry {
                let retry = release.clone();
                inner = inner.child(
                    row()
                        .key("update-retry")
                        .role("button")
                        .label("Retry update")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .px(8.)
                        .h(28.)
                        .center()
                        .radius(6.)
                        .hover(t.hover)
                        .child(t.label("Retry", 12.5, 600., t.ink))
                        .on_press(move |s: &mut State, tx: &mut Tx| match &retry {
                            Some(rel) => start_install(s, rel.clone(), tx),
                            None => start_check(s, true),
                        }),
                );
            }
            inner = inner.child(
                t.icon_btn("update-error-dismiss", "Dismiss", &s.icons.x, false)
                    .size(26., 26.)
                    .on_press(dismiss),
            );
            (width, 40., 10., inner)
        }
    };

    // Pin bottom-right strictly so morphing only adjusts left/top edges from the corner.
    let morph = ui::ease(0.20);
    Some(
        el().key("update-banner")
            .absolute((w - card_w - 16.).max(16.), bottom - card_h)
            .size(card_w, card_h)
            .radius(radius)
            .clip_rounded(radius)
            .fill(t.stage)
            .border(1., t.edge)
            .shadow(6., 20., t.paper_shadow)
            .origin(1., 1.)
            .transition(rune::Transition::opacity())
            .transition_motion(ui::ease(0.14), ui::ease(0.12))
            .animated_changes()
            .frame_motion(morph)
            .child(inner),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(version: &str) -> Manifest {
        let mut platforms = BTreeMap::new();
        platforms.insert(
            "linux-x86_64".into(),
            PlatformAsset {
                url: format!(
                    "https://github.com/Qrucio/filesmith/releases/download/v{version}/filesmith-v{version}-linux-x86_64.zip"
                ),
                sha256: "a".repeat(64),
                size: 1024,
                entry: "filesmith".into(),
            },
        );
        Manifest {
            version: version.into(),
            notes_url: None,
            notes: Some("Bug fixes".into()),
            platforms,
        }
    }

    #[test]
    fn fallback_uses_only_filesmith_assets_and_pins_the_archive_tag() {
        let base = "https://api.github.com/repos/Qrucio/filesmith/releases";
        assert_eq!(
            api_lookup(MANIFEST_URL),
            Some((format!("{base}/latest"), "latest.json"))
        );
        let m = sample_manifest("0.2.0");
        let url = &m.platforms["linux-x86_64"].url;
        assert_eq!(
            api_lookup(url),
            Some((
                format!("{base}/tags/v0.2.0"),
                "filesmith-v0.2.0-linux-x86_64.zip"
            ))
        );
        for bad in [
            url.replace(REPO, "other/repo"),
            url.replace("v0.2.0", "latest"),
            url.replace("v0.2.0/", "v0.2.0/subdir/"),
            url.replace("https:", "http:"),
        ] {
            assert_eq!(api_lookup(&bad), None);
        }
    }

    #[tokio::test]
    async fn network_errors_do_not_expose_request_urls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(100))
            .build()
            .unwrap();
        let err = send_request(client.get(format!("http://{addr}/asset?token=private")))
            .await
            .unwrap_err();
        assert_eq!(err, "Update request timed out");
    }

    #[test]
    fn failed_checks_retry_early_even_after_restart() {
        let mut data: Persisted = serde_json::from_str(r#"{"last_check":1000}"#).unwrap();
        record_check(&mut data, false, 1100);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state");
        save_persisted(&file, &data);
        let mut data = load_persisted(&file);
        assert_eq!(data.last_check, 1000);
        assert_eq!(next_check_delay(&data, 1160), RETRY_INTERVAL_SECS - 60);
        assert_eq!(
            next_check_delay(&data, 1100 + RETRY_INTERVAL_SECS),
            STARTUP_DELAY.as_secs()
        );
        record_check(&mut data, true, 2000);
        assert_eq!(next_check_delay(&data, 2000), CHECK_INTERVAL_SECS);
    }

    #[test]
    fn validates_urls_hashes_and_entry_names() {
        assert!(
            validate_release_url(
                "https://github.com/Qrucio/filesmith/releases/download/v0.2.0/app.zip"
            )
            .is_ok()
        );
        assert!(
            validate_release_url(
                "https://objects.githubusercontent.com/github-production-release-asset/123"
            )
            .is_ok()
        );
        assert!(validate_release_url("http://github.com/Qrucio/filesmith").is_err());
        assert!(validate_release_url("https://user:pass@github.com/a").is_err());
        assert!(validate_release_url("https://evilgithub.com/a").is_err());
        assert!(validate_release_url("https://example.com/app.zip").is_err());

        assert!(validate_sha256(&"AB".repeat(32)).is_ok());
        assert!(validate_sha256("abcd").is_err());
        assert!(validate_sha256(&"z".repeat(64)).is_err());

        assert!(validate_entry_name("filesmith").is_ok());
        assert!(validate_entry_name("filesmith.exe").is_ok());
        assert!(validate_entry_name("../filesmith").is_err());
        assert!(validate_entry_name("dir/filesmith").is_err());
        assert!(validate_entry_name("dir\\filesmith").is_err());
        assert!(validate_entry_name("").is_err());
        assert!(validate_entry_name(".").is_err());
    }

    #[test]
    fn compares_semver_and_rejects_downgrades() {
        let m = sample_manifest("0.2.0");
        let res = eval_manifest(m, "0.1.0", Some("linux-x86_64"))
            .unwrap()
            .unwrap();
        assert_eq!(res.version, "0.2.0");
        assert_eq!(
            res.notes_url,
            "https://github.com/Qrucio/filesmith/releases/tag/v0.2.0"
        );
        assert!(res.asset.is_some());

        assert!(
            eval_manifest(sample_manifest("0.1.0"), "0.1.0", Some("linux-x86_64"))
                .unwrap()
                .is_none()
        );
        assert!(
            eval_manifest(sample_manifest("0.0.9"), "0.1.0", Some("linux-x86_64"))
                .unwrap()
                .is_none()
        );
        assert!(
            eval_manifest(sample_manifest("v0.1.1"), "0.1.0", Some("linux-x86_64"))
                .unwrap()
                .is_some()
        );

        // Unsupported platform still surfaces release notes without an installable asset.
        let win = eval_manifest(sample_manifest("0.2.0"), "0.1.0", Some("windows-x86_64"))
            .unwrap()
            .unwrap();
        assert!(win.asset.is_none());
    }

    #[test]
    fn extracts_and_atomically_replaces_binary() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = tempfile::tempfile_in(dir.path()).unwrap();
        let target_path = dir.path().join("filesmith");
        fs::write(&target_path, b"old-binary").unwrap();

        #[cfg(target_os = "linux")]
        let payload: &[u8] = b"\x7fELFnew-binary-contents";
        #[cfg(target_os = "windows")]
        let payload: &[u8] = b"MZnew-binary-contents";
        #[cfg(target_os = "macos")]
        let payload: &[u8] = &[0xcf, 0xfa, 0xed, 0xfe, 1, 2, 3, 4];
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let payload: &[u8] = b"new-binary-contents";

        {
            let mut writer = zip::ZipWriter::new(&mut archive);
            writer
                .start_file("filesmith", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(payload).unwrap();
            writer.finish().unwrap();
        }

        let staged = extract_entry_to_temp(archive, "filesmith", dir.path()).unwrap();
        replace_executable(staged, &target_path).unwrap();
        assert_eq!(fs::read(&target_path).unwrap(), payload);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&target_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }

    #[test]
    fn later_keeps_the_next_check_and_does_not_skip_the_release() {
        let mut s = State::empty();
        let mut tx = Tx::default();
        let persisted = Persisted {
            last_check: 1000,
            ..Default::default()
        };
        assert_eq!(next_check_delay(&persisted, 1060), CHECK_INTERVAL_SECS - 60);
        assert_eq!(next_check_delay(&persisted, 999), STARTUP_DELAY.as_secs());
        let release = eval_manifest(sample_manifest("0.2.0"), "0.1.1", platform_key())
            .unwrap()
            .unwrap();
        s.updater.phase = Phase::Available {
            release,
            can_install: true,
        };
        schedule(&mut s, &mut tx, CHECK_INTERVAL_SECS);
        let next = s.updater.scheduled_at.unwrap();
        dismiss(&mut s, &mut tx);
        assert_eq!(s.updater.phase, Phase::Idle);
        assert_eq!(s.updater.scheduled_at, Some(next));
    }

    #[test]
    fn background_update_is_quiet_and_failures_retry_without_a_prompt() {
        let mut s = State::empty();
        let mut tx = Tx::default();
        s.updater.background = true;
        let release = eval_manifest(sample_manifest("0.2.0"), "0.1.1", platform_key())
            .unwrap()
            .unwrap();
        for phase in [
            Phase::Checking,
            Phase::Downloading {
                version: release.version.clone(),
                percent: Some(56),
            },
            Phase::Installing {
                version: release.version.clone(),
            },
        ] {
            s.updater.phase = phase;
            assert!(s.updater.busy());
            assert!(!s.updater.banner_visible());
        }
        install_failed(&mut s, &mut tx, release, "Interrupted".into());
        assert_eq!(
            s.updater.scheduled_at,
            Some(tx.clock() + RETRY_INTERVAL_SECS as f64)
        );
        assert_eq!(s.updater.phase, Phase::Idle);
        assert!(s.updater.installed.is_none());
    }

    #[cfg(not(feature = "dev"))]
    #[test]
    fn manual_check_reveals_the_existing_download() {
        let mut s = State::empty();
        s.updater.background = true;
        let phase = Phase::Downloading {
            version: "0.2.0".into(),
            percent: Some(56),
        };
        s.updater.phase = phase.clone();
        start_check(&mut s, true);
        assert_eq!(s.updater.phase, phase);
        assert!(s.updater.banner_visible());
    }

    #[cfg(not(feature = "dev"))]
    #[test]
    fn installed_update_survives_dismissing_the_restart_prompt() {
        let mut s = State::empty();
        s.updater.background = true;
        s.updater
            .ready("0.2.0".into(), PathBuf::from("/app/filesmith"));
        assert!(s.updater.banner_visible());
        dismiss(&mut s, &mut Tx::default());
        assert!(!s.updater.banner_visible());
        start_check(&mut s, true);
        assert_eq!(
            s.updater.phase,
            Phase::Ready {
                version: "0.2.0".into()
            }
        );
        assert!(!s.updater.busy());
    }

    #[test]
    fn up_to_date_stays_in_update_banner_and_expires() {
        let mut s = State::empty();
        let mut tx = Tx::default();
        s.updater.phase = Phase::Checking;
        assert!(s.updater.banner_visible());
        assert_eq!(banner_height(&s), 40.);
        s.updater.show_up_to_date(&mut tx);
        assert_eq!(s.updater.phase, Phase::UpToDate);
        assert!(s.updater.banner_visible());
        assert!(!s.updater.busy());
        assert_eq!(banner_height(&s), 40.);
        let until = s.updater.up_to_date_until.unwrap();
        assert!(!poll(&mut s, until - 0.1, &mut tx));
        assert_eq!(s.updater.phase, Phase::UpToDate);
        assert!(poll(&mut s, until, &mut tx));
        assert_eq!(s.updater.phase, Phase::Idle);
        assert!(!s.updater.banner_visible());
        assert_eq!(banner_height(&s), 0.);
    }

    #[test]
    fn notifications_stay_pinned_to_bottom_right_during_morphs() {
        let mut s = State::empty();
        s.updater.phase = Phase::Checking;
        let (w, h) = (960., 640.);
        let mut rt = rune::Runtime::new(s, crate::view, (w, h), rune::Env::default());
        let rect = |rt: &rune::Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect
        };
        let assert_corner = |r: [f32; 4], right: f32, bottom: f32, label: &str| {
            assert!(
                (r[0] + r[2] - right).abs() < 0.75,
                "{label}: right edge drifted ({r:?}, expected {right})"
            );
            assert!(
                (r[1] + r[3] - bottom).abs() < 0.75,
                "{label}: bottom edge drifted ({r:?}, expected {bottom})"
            );
        };

        rt.frame(0.);
        let r_check = rect(&rt, "update-banner");
        assert_corner(r_check, w - 16., h - 16., "checking");

        let release = eval_manifest(sample_manifest("0.2.0"), "0.1.8", platform_key())
            .unwrap()
            .unwrap();
        for (name, next_phase) in [
            ("up_to_date", Phase::UpToDate),
            (
                "downloading",
                Phase::Downloading {
                    version: "0.2.0".into(),
                    percent: Some(42),
                },
            ),
            (
                "installing",
                Phase::Installing {
                    version: "0.2.0".into(),
                },
            ),
            (
                "ready",
                Phase::Ready {
                    version: "0.2.0".into(),
                },
            ),
            (
                "error",
                Phase::Error {
                    message: "Network timeout".into(),
                    release: None,
                    can_install: false,
                },
            ),
            (
                "available",
                Phase::Available {
                    release,
                    can_install: true,
                },
            ),
        ] {
            rt.update(|s, tx| {
                s.updater.phase = next_phase;
                tx.animated();
            });
            for step in [0.0, 0.05, 0.10, 0.16, 0.25] {
                rt.frame(step);
                let r = rect(&rt, "update-banner");
                assert_corner(r, w - 16., h - 16., &format!("{name} @ {step}"));
            }
        }

        // Quick feedback and error notices also anchor to the bottom-right and stack cleanly above update-banner.
        let banner_top = rect(&rt, "update-banner")[1];
        rt.update(|s, tx| {
            feedback::copied(s, "Text copied", tx);
        });
        rt.frame(0.25);
        let fb = rect(&rt, "quick-feedback");
        assert_corner(fb, w - 16., banner_top - 8., "quick-feedback");

        rt.update(|s, tx| {
            s.message = "Could not open file".into();
            tx.animated();
        });
        rt.frame(0.25);
        let note = rect(&rt, "notice");
        assert_corner(note, w - 16., banner_top - 8., "notice");

        // When no update banner is visible on home, notice clears the version badge on the right.
        rt.update(|s, tx| {
            s.updater.phase = Phase::Idle;
            tx.animated();
        });
        rt.frame(0.25);
        let note_home = rect(&rt, "notice");
        assert_corner(note_home, w - 16., h - 50., "notice-home");
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    #[ignore = "downloads the public GitHub release into a temporary directory"]
    fn public_release_round_trip() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let manifest = rt.block_on(fetch_manifest()).unwrap();
        let release = eval_manifest(manifest, "0.0.0", platform_key())
            .unwrap()
            .unwrap();
        assert_eq!(release.version, CURRENT_VERSION);
        let asset = release.asset.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let archive = rt
            .block_on(download_and_verify(&asset, dir.path(), |_| {}))
            .unwrap();
        let staged = extract_entry_to_temp(archive, &asset.entry, dir.path()).unwrap();
        let target = dir.path().join("filesmith");
        fs::write(&target, b"previous version").unwrap();
        replace_executable(staged, &target).unwrap();
        let output = std::process::Command::new(&target)
            .arg("--version")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            format!("filesmith {CURRENT_VERSION}")
        );
        assert!(
            std::process::Command::new(target)
                .env("XDG_CACHE_HOME", dir.path().join("cache"))
                .arg("--check-runtime")
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn rejects_invalid_binary_magic() {
        assert!(verify_binary_magic(b"not a binary").is_err());
        assert!(verify_binary_magic(b"").is_err());
    }

    #[test]
    fn persists_throttle_and_skip_state() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("update.json");
        assert_eq!(
            next_check_delay(&load_persisted(&file), 1_000),
            STARTUP_DELAY.as_secs()
        );
        save_persisted(
            &file,
            &Persisted {
                last_check: 1_000,
                skipped_version: Some("0.2.0".into()),
                ..Default::default()
            },
        );
        let loaded = load_persisted(&file);
        assert_eq!(loaded.skipped_version.as_deref(), Some("0.2.0"));
        assert_eq!(
            next_check_delay(&loaded, 1_000 + 60),
            CHECK_INTERVAL_SECS - 60
        );
        assert_eq!(
            next_check_delay(&loaded, 1_000 + CHECK_INTERVAL_SECS),
            STARTUP_DELAY.as_secs()
        );
        assert!(is_dir_writable(dir.path()));
        assert!(is_dev_binary(Path::new("/tmp/app/target/debug/filesmith")));
        assert!(!is_dev_binary(Path::new(
            "/home/user/.local/share/filesmith/filesmith"
        )));
    }
}
