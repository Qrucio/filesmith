//! Sources and episode order are independent of the tab strip.
use super::*;
use std::{path::Path, sync::LazyLock};
mod dialog;
mod torrent;
pub(crate) use dialog::{Form, dialog, show, submit};

#[derive(Default)]
pub struct Video {
    pub url: Option<String>,
    pub torrent: Option<torrent::Job>,
    pub items: Arc<[Item]>,
    pub current: usize,
    pub loading_list: bool,
    pub auto: bool,
    pub saved_auto: Option<bool>,
    pub languages: [String; 2],
    pub delay: i32,
    pub buffering: bool,
    pub resume_at: Option<f64>,
    pub resume_dismissed: bool,
    pub resume_hide_at: Option<f64>,
}
impl Video {
    pub fn status(&self) -> String {
        let stage = if self.url.is_none() {
            "Finding peers…"
        } else if self.buffering || self.torrent.is_some() {
            "Buffering…"
        } else {
            "Connecting…"
        };
        self.torrent
            .as_ref()
            .map_or_else(|| stage.into(), |job| job.status(stage))
    }

    pub fn remote(&self) -> bool {
        self.url.is_some() || self.torrent.is_some()
    }
}
pub struct Item {
    pub path: PathBuf,
    pub url: Option<String>,
    pub size: u64,
    pub label: String,
}
pub fn network(p: &Path) -> bool {
    p.to_str().is_some_and(|s| {
        s.split_once("://")
            .is_some_and(|(scheme, _)| !scheme.contains(['/', '\\']))
            || s.starts_with("magnet:")
    })
}
fn parse(raw: &str) -> Result<url::Url, &'static str> {
    let raw = raw.trim();
    if raw.len() > 16384 || raw.chars().any(char::is_control) {
        return Err("Paste a single media address.");
    }
    let u = url::Url::parse(raw)
        .map_err(|_| "Enter the complete link, including https:// or magnet:")?;
    match u.scheme() {
        "http" | "https" | "rtsp" | "rtsps" | "rtmp" | "rtmps" if u.host_str().is_some() => Ok(u),
        "magnet"
            if u.query_pairs().any(|(k, v)| {
                k == "xt" && v.starts_with("urn:btih:") && matches!(v.len(), 41 | 49)
            }) =>
        {
            Ok(u)
        }
        "magnet" => Err("This magnet needs a BitTorrent v1 info hash."),
        _ => Err("Use HTTP, HTTPS, RTSP, RTMP or a magnet link."),
    }
}
pub fn link(p: &Path) -> Result<(String, String, bool), &'static str> {
    let u = parse(p.to_str().unwrap_or_default())?;
    Ok((u.to_string(), title(&u), is_torrent(&u)))
}
fn is_torrent(u: &url::Url) -> bool {
    u.scheme() == "magnet" || u.path().to_ascii_lowercase().ends_with(".torrent")
}
fn title(u: &url::Url) -> String {
    if is_torrent(u) {
        return "Torrent".into();
    }
    u.host_str().unwrap_or("Stream").to_owned()
}

// Match the series prefix, not arbitrary neighbours in Downloads. Ignore
// release group, resolution and checksum tags. Keep season and episode numeric.
fn episode_label(path: &Path) -> String {
    static RELEASE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\[[^\]]+\]").unwrap());
    let raw = path.file_stem().unwrap_or_default().to_string_lossy();
    let cleaned = RELEASE
        .replace_all(&raw, " ")
        .replace(['_', '.'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        raw.into_owned()
    } else {
        cleaned
    }
}

fn episode(path: &Path) -> Option<(String, u32, u32)> {
    static TAGS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());
    static EXPLICIT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)^(.*?)(?:\bs(\d{1,3})\s*e|\b(?:episode|ep|e)\s*|\b(\d{1,2})x)([0-9]{1,4})(?:v\d+)?(?:\s|$)",
        )
        .unwrap()
    });
    static TRAILING: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(.*)(?:^|\s)([0-9]{1,4})(?:v\d+)?(?:\s|$)").unwrap()
    });
    let stem = path.file_stem()?.to_str()?.replace(['.', '_', '-'], " ");
    let cleaned = TAGS.replace_all(&stem, " ");
    let trimmed = cleaned.trim();
    let (prefix, season, num_str) = if let Some(c) = EXPLICIT.captures(trimmed) {
        (
            c[1].to_owned(),
            c.get(2)
                .or(c.get(3))
                .and_then(|v| v.as_str().parse().ok())
                .unwrap_or(1),
            c[4].to_owned(),
        )
    } else if let Some(c) = TRAILING.captures(trimmed) {
        (c[1].to_owned(), 1, c[2].to_owned())
    } else {
        return None;
    };
    let num = num_str.parse().ok()?;
    if num >= 1900 {
        return None;
    }
    Some((
        prefix
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase(),
        season,
        num,
    ))
}
fn siblings(path: &Path) -> Vec<Item> {
    let Some((show, _, _)) = episode(path) else {
        return vec![];
    };
    let Some(dir) = path.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return vec![];
    };
    let mut rows = Vec::new();
    for entry in dir.flatten() {
        let p = entry.path();
        if entry.file_name().as_encoded_bytes().starts_with(b".")
            || Kind::of(&p).ok() != Some(Kind::Video)
            || !entry.file_type().is_ok_and(|x| x.is_file())
        {
            continue;
        }
        if let Some((name, season, n)) = episode(&p)
            && name == show
        {
            rows.push((season, n, p));
        }
    }
    rows.sort();
    rows.dedup_by(|a, b| {
        if (a.0, a.1) != (b.0, b.1) {
            return false;
        }
        if a.2 == path {
            std::mem::swap(a, b);
        }
        true
    });
    rows.into_iter()
        .map(|(_, _, path)| Item {
            label: episode_label(&path),
            path,
            url: None,
            size: 0,
        })
        .collect()
}

impl State {
    pub fn scan_episodes(&mut self) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let Some(d) = self.doc_mut() else { return };
        if d.video.remote() || d.video.loading_list || !d.video.items.is_empty() {
            return;
        }
        let Some(path) = d.path.clone() else { return };
        let id = d.id;
        d.video.loading_list = true;
        let _ = rune::task::spawn_background("episode list", move || {
            let list = siblings(&path);
            handle.update(move |s: &mut State, tx| {
                let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                    return;
                };
                d.video.loading_list = false;
                if list.len() > 1
                    && let Some(i) = list.iter().position(|x| x.path == path)
                {
                    d.video.current = i;
                    d.video.items = list.into();
                    d.video.auto = d.video.saved_auto.take().unwrap_or(true);
                }
                tx.instant();
            });
        });
    }
    pub fn episode_by(&mut self, step: isize) -> bool {
        self.doc()
            .and_then(|d| d.video.current.checked_add_signed(step))
            .is_some_and(|i| self.episode_at(i))
    }
    pub fn episode_at(&mut self, i: usize) -> bool {
        let Some(slot) = self.active else {
            return false;
        };
        let d = &self.docs[slot];
        let Some(item) = d.video.items.get(i) else {
            return false;
        };
        self.player.episodes_open = false;
        if i == d.video.current {
            return false;
        }
        let path = item.path.clone();
        let url = item.url.clone();
        let languages = d.video.languages.clone();
        let rate = d.playback_rate;
        let auto = d.video.auto;
        if url.is_none()
            && let Some(index) = self
                .docs
                .iter()
                .position(|d| d.path.as_ref() == Some(&path))
        {
            let next = &mut self.docs[index];
            next.resume_paused = false;
            next.video.languages = languages;
            next.playback_rate = rate;
            next.video.auto = auto;
            if next.video.items.is_empty() {
                next.video.saved_auto = Some(auto);
            }
            next.tracks = Default::default();
            if next.data.duration() > 0. && next.time >= next.data.duration() - 0.1 {
                next.time = 0.;
            }
            self.select_tab(index);
            return true;
        }
        // Switching episodes replaces this tab without going through close_tab.
        if let Some(tab) = session::Tab::capture(d) {
            self.remembered.remember(&tab);
        }
        self.leave_tab();
        let mut video = std::mem::take(&mut self.docs[slot].video);
        video.current = i;
        video.url = url;
        video.delay = 0;
        video.buffering = false;
        let mut doc = State::make_doc(
            self.next_id,
            Some(path.clone()),
            file_stem_of(&path),
            Kind::Video,
        );
        self.next_id += 1;
        if !video.remote() {
            // Progress and synchronization belong to the episode. Keep the
            // current series' language, autoplay and playback speed.
            self.remembered.apply(&mut doc);
            video.delay = doc.video.delay;
            video.resume_at = doc.video.resume_at;
            video.resume_dismissed = false;
            video.resume_hide_at = None;
        }
        doc.video = video;
        doc.playback_rate = rate;
        self.docs[slot] = doc;
        self.tab_labels.take();
        self.activate();
        true
    }
    pub fn play_link(&mut self, source: String, name: String, p2p: bool) {
        self.message.clear();
        let id = self.next_id;
        self.next_id += 1;
        // Only a display label travels through tab titles, tooltips and search.
        let mut d = Self::make_doc(
            id,
            Some(PathBuf::from(format!("Stream {id}")).join(&name)),
            name,
            Kind::Video,
        );
        if p2p {
            let Some(handle) = self.handle.clone() else {
                return;
            };
            match torrent::launch(source, id, handle) {
                Ok(job) => d.video.torrent = Some(job),
                Err(e) => {
                    self.message = e;
                    return;
                }
            }
        } else {
            d.video.url = Some(source);
        }
        self.docs.push(d);
        self.tab_labels.take();
        self.select_tab(self.docs.len() - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn episode_order_and_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        for n in [
            "[Test] North - 10 [1080p].mkv",
            "North - 2.mkv",
            "North - 02.mp4",
            "South - 3.mp4",
            "North - 3.srt",
            "North - 1.mkv",
        ] {
            std::fs::write(dir.path().join(n), []).unwrap();
        }
        let rows = siblings(&dir.path().join("North - 2.mkv"));
        assert_eq!(rows.len(), 3);
        assert!(rows[1].path.ends_with("North - 2.mkv"));
        assert_eq!(
            episode(Path::new("Orbit.S02E11.Dual.Audio.mkv")),
            Some(("orbit".into(), 2, 11))
        );
        assert_eq!(
            episode(Path::new("Doctor.Who.2005.S01E01.mkv")),
            Some(("doctor who 2005".into(), 1, 1))
        );
        assert_eq!(
            episode(Path::new("Show.2024.03.mkv")),
            Some(("show 2024".into(), 1, 3))
        );
        assert_eq!(
            episode(Path::new("Show.2024.Ep.02.mkv")),
            Some(("show 2024".into(), 1, 2))
        );
        assert_eq!(
            episode(Path::new("Show.2024.1x04.720p.mkv")),
            Some(("show 2024".into(), 1, 4))
        );
        assert!(episode(Path::new("Movie (2024) [1080p].mp4")).is_none());
        assert!(episode(Path::new("Movie 2024 [1080p].mp4")).is_none());
    }
    #[test]
    fn only_explicit_media_protocols() {
        for s in [
            "file:///etc/hosts",
            "av://test",
            "http://",
            "magnet:?dn=bad",
            "pipe://1",
        ] {
            assert!(parse(s).is_err());
        }
        let u = parse("https://user:password@example.org/video.m3u8?secret=token").unwrap();
        assert_eq!(title(&u), "example.org");
        assert!(is_torrent(
            &parse("https://example.org/test.torrent?x").unwrap()
        ));
    }
}
