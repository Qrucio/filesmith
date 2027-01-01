//! Sibling tracks are queue entries, never hidden tabs. Scan only this directory,
//! reading tags without decoding embedded artwork for every file.
use super::*;
use lofty::{config::ParseOptions, probe::Probe, tag::ItemKey};
use std::cmp::Ordering as Cmp;

pub struct Track {
    pub path: PathBuf,
    pub song: Song,
    pub id: u64,
}

#[derive(Default)]
pub struct Folder {
    pub tracks: Vec<Track>,
    pub current: usize,
    pub scanning: bool,
    cancelled: Arc<AtomicBool>,
    order: std::cell::RefCell<Option<QueueOrder>>,
}

// The folder contents are immutable after discovery. Playback ticks and
// virtual list rows can share this order, even across song changes.
struct QueueOrder {
    key: Option<u64>,
    indices: Arc<[usize]>,
}

impl Folder {
    pub(super) fn order(&self, shuffle: Option<&(u64, std::hash::RandomState)>) -> Arc<[usize]> {
        let key = shuffle.map(|(first, seed)| seed.hash_one(first));
        let mut cached = self.order.borrow_mut();
        if let Some(order) = cached.as_ref().filter(|o| o.key == key) {
            return order.indices.clone();
        }
        let mut indices: Vec<_> = (0..self.tracks.len()).collect();
        if let Some((first, seed)) = shuffle {
            indices.sort_by_cached_key(|&i| {
                let id = self.tracks[i].id;
                (id != *first, seed.hash_one(id))
            });
        }
        let indices: Arc<[usize]> = indices.into();
        *cached = Some(QueueOrder {
            key,
            indices: indices.clone(),
        });
        indices
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

pub(super) fn tags(file: &lofty::file::TaggedFile) -> Song {
    let mut song = Song {
        duration: file.properties().duration().as_secs_f64(),
        ..Song::default()
    };
    for tag in file.primary_tag().into_iter().chain(file.tags()) {
        for (field, value) in [
            (&mut song.title, tag.title()),
            (&mut song.artist, tag.artist()),
            (&mut song.album, tag.album()),
            (
                &mut song.album_artist,
                tag.get_string(ItemKey::AlbumArtist).map(Into::into),
            ),
        ] {
            if field.is_empty()
                && let Some(v) = value
            {
                *field = v
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(512)
                    .collect();
            }
        }
        song.track = song.track.or(tag.track().filter(|n| *n > 0));
        song.disc = song.disc.or(tag.disk().filter(|n| *n > 0));
    }
    song
}

// Compare digit runs without overflow or a dependency on locale settings.
pub(crate) fn natural(mut a: &str, mut b: &str) -> Cmp {
    while !a.is_empty() && !b.is_empty() {
        if a.as_bytes()[0].is_ascii_digit() && b.as_bytes()[0].is_ascii_digit() {
            let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
            let (left, right) = (digits(a), digits(b));
            let (x, y) = (
                a[..left].trim_start_matches('0'),
                b[..right].trim_start_matches('0'),
            );
            let cmp = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if cmp != Cmp::Equal {
                return cmp;
            }
            a = &a[left..];
            b = &b[right..];
        } else {
            let x = a.chars().next().unwrap();
            let y = b.chars().next().unwrap();
            if x != y {
                return x.cmp(&y);
            }
            a = &a[x.len_utf8()..];
            b = &b[y.len_utf8()..];
        }
    }
    a.len().cmp(&b.len())
}

struct Candidate {
    path: PathBuf,
    song: Song,
    album: String,
    artist: String,
    name: String,
}
impl Candidate {
    fn new(path: PathBuf, song: Song) -> Self {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let album_artist = if song.album_artist.is_empty() {
            &song.artist
        } else {
            &song.album_artist
        };
        Self {
            path,
            name,
            album: song.album.to_lowercase(),
            artist: album_artist.to_lowercase(),
            song,
        }
    }
    fn compare(&self, other: &Self, album: &str, artist: &str) -> Cmp {
        let group = |c: &Self| {
            if c.album == album && (album.is_empty() || c.artist == artist) {
                0
            } else if c.album.is_empty() {
                2
            } else {
                1
            }
        };
        group(self)
            .cmp(&group(other))
            .then_with(|| natural(&self.album, &other.album))
            .then_with(|| self.artist.cmp(&other.artist))
            .then_with(|| {
                self.song
                    .disc
                    .unwrap_or(1)
                    .cmp(&other.song.disc.unwrap_or(1))
            })
            .then_with(|| {
                self.song
                    .track
                    .unwrap_or(u32::MAX)
                    .cmp(&other.song.track.unwrap_or(u32::MAX))
            })
            .then_with(|| natural(&self.name, &other.name))
            .then_with(|| self.path.cmp(&other.path))
    }
}

fn scan(selected: &Path, cancelled: &AtomicBool) -> Vec<Track> {
    let Some(dir) = selected.parent().and_then(|p| std::fs::read_dir(p).ok()) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let (mut album, mut artist) = (String::new(), String::new());
    for entry in dir.flatten() {
        if cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let path = entry.path();
        if path != selected
            && (entry.file_name().as_encoded_bytes().starts_with(b".")
                || !entry.file_type().is_ok_and(|t| t.is_file())
                || Kind::of(&path).ok() != Some(Kind::Audio))
        {
            continue;
        }
        let file = Probe::open(&path).ok().and_then(|probe| {
            probe
                .options(ParseOptions::new().read_cover_art(false))
                .read()
                .ok()
        });
        let song = file.as_ref().map(tags).unwrap_or_default();
        let candidate = Candidate::new(path, song);
        if selected == candidate.path {
            album = candidate.album.clone();
            artist = candidate.artist.clone();
        }
        rows.push(candidate);
    }
    rows.sort_by(|a, b| a.compare(b, &album, &artist));
    rows.into_iter()
        .map(|c| Track {
            path: c.path,
            song: c.song,
            id: 0,
        })
        .collect()
}

impl State {
    pub(crate) fn scan_folder(&mut self) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        if self.audio_tabs {
            return;
        }
        let Some(doc) = self
            .doc_mut()
            .filter(|d| d.kind() == Kind::Audio && !d.video.remote() && d.folder.is_none())
        else {
            return;
        };
        let Some(path) = doc.path.clone() else { return };
        let id = doc.id;
        let mut folder = Folder::default();
        folder.scanning = true;
        let cancelled = folder.cancelled.clone();
        doc.folder = Some(folder);
        if rune::task::spawn_background("music folder", move || {
            let mut tracks = scan(&path, &cancelled);
            handle.update(move |s: &mut State, tx| {
                let Some(doc) = s.docs.iter_mut().find(|d| d.id == id) else {
                    return;
                };
                let Some(folder) = doc.folder.as_mut() else {
                    return;
                };
                if !Arc::ptr_eq(&cancelled, &folder.cancelled) {
                    return;
                }
                folder.scanning = false;
                if let Some(i) = tracks.iter().position(|t| t.path == path) {
                    for track in &mut tracks {
                        track.id = s.next_id;
                        s.next_id += 1;
                    }
                    tracks[i].id = id;
                    folder.current = i;
                    folder.tracks = tracks;
                }
                tx.instant();
            });
        })
        .is_err()
        {
            doc.folder = None;
        }
    }
    pub(crate) fn folder_queue(&self) -> Option<&Folder> {
        let folder = self.doc()?.folder.as_ref()?;
        (folder.tracks.len() > 1 && !self.audio_tabs).then_some(folder)
    }

    pub(super) fn play_neighbor(&mut self, index: usize, tx: &mut Tx) {
        let Some(slot) = self.active else { return };
        let Some(folder) = self.folder_queue() else {
            return;
        };
        let Some(next) = folder.tracks.get(index) else {
            return;
        };
        if index == folder.current {
            return;
        }
        let existing = self
            .docs
            .iter()
            .position(|d| d.path.as_ref() == Some(&next.path));
        let mut doc = State::make_doc(
            self.next_id,
            Some(next.path.clone()),
            file_stem_of(&next.path),
            Kind::Audio,
        );
        let mut song = next.song.clone();
        if song.thumb.is_none()
            && !song.album.is_empty()
            && let Some(previous) = self.docs[slot].song.as_ref()
            && song.album == previous.album
            && song.album_artist == previous.album_artist
        {
            // Keep the album visible while the next track's own cover decodes.
            song.thumb = previous.thumb.clone();
            song.backdrop = previous.backdrop.clone();
        }
        doc.song = Some(song);
        doc.data.info.duration = next.song.duration;
        self.next_id += 1;
        self.leave_tab();
        let mut folder = self.docs[slot].folder.take().unwrap();
        if let Some(song) = self.docs[slot].song.take() {
            folder.tracks[folder.current].song = song;
        }
        folder.current = index;
        if let Some(i) = existing {
            self.docs[i].folder = Some(folder);
            self.docs[i].time = 0.;
            self.docs[i].resume_paused = false;
            self.active = Some(i);
        } else {
            if let Some(tab) = session::Tab::capture(&self.docs[slot]) {
                self.remembered.remember(&tab);
            }
            self.remembered.apply(&mut doc);
            doc.folder = Some(folder);
            self.docs[slot] = doc;
            self.tab_labels.take();
        }
        self.activate();
        self.reveal(tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_folder_reuses_its_order_during_playback() {
        let mut folder = Folder::default();
        folder.tracks = (0..5000)
            .map(|id| Track {
                path: PathBuf::new(),
                song: Song::default(),
                id,
            })
            .collect();
        let shuffle = (1650, std::hash::RandomState::new());
        let order = folder.order(Some(&shuffle));
        assert_eq!(order[0], 1650);
        folder.current = order[1];
        assert!(Arc::ptr_eq(&order, &folder.order(Some(&shuffle))));
        assert!(folder.order(None).iter().copied().eq(0..5000));
    }
    #[test]
    fn scan_reads_tags_and_keeps_only_sibling_audio() {
        use lofty::{
            config::WriteOptions,
            prelude::TagExt,
            tag::{Tag, TagType},
        };
        let dir = tempfile::tempdir().unwrap();
        let source = engine::resolve_sample("afterglow.flac").unwrap();
        let mut paths = vec![];
        for (file, n) in [("aaa.flac", 10), ("zzz.flac", 2), (".hidden.flac", 3)] {
            let path = dir.path().join(file);
            std::fs::copy(&source, &path).unwrap();
            let mut tag = Tag::new(TagType::VorbisComments);
            tag.set_track(n);
            tag.set_disk(2);
            tag.set_album("Album".into());
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
            paths.push(path);
        }
        std::fs::write(dir.path().join("notes.pdf"), b"").unwrap();
        std::fs::create_dir(dir.path().join("nested.flac")).unwrap();
        let tracks = scan(&paths[0], &AtomicBool::new(false));
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].path, paths[1]);
        assert_eq!(tracks[1].song.track, Some(10));
        assert_eq!(tracks[1].song.disc, Some(2));
        assert!(scan(&paths[0], &AtomicBool::new(true)).is_empty());
    }
    #[test]
    fn album_disc_and_track_win_over_filenames() {
        let mut list = [
            ("a", 2, 1, "1"),
            ("a", 1, 10, "2"),
            ("a", 1, 2, "3"),
            ("b", 1, 1, "0"),
        ]
        .map(|(album, disc, track, name)| {
            Candidate::new(
                name.into(),
                Song {
                    album: album.into(),
                    disc: Some(disc),
                    track: Some(track),
                    ..Default::default()
                },
            )
        });
        list.sort_by(|a, b| a.compare(b, "a", ""));
        assert_eq!(list.map(|c| c.name), ["3", "2", "1", "0"]);
        assert_eq!(natural("錄音 2.wav", "錄音 10.wav"), Cmp::Less);
    }

    #[test]
    fn missing_album_artist_falls_back_to_artist_for_grouping() {
        let mut list = [
            Candidate::new(
                "other.flac".into(),
                Song {
                    album: "Other".into(),
                    artist: "Someone".into(),
                    track: Some(1),
                    ..Default::default()
                },
            ),
            Candidate::new(
                "t2.flac".into(),
                Song {
                    album: "Fjord".into(),
                    album_artist: "North Atlas".into(),
                    artist: "North Atlas".into(),
                    track: Some(2),
                    ..Default::default()
                },
            ),
            Candidate::new(
                "t1.flac".into(),
                Song {
                    album: "Fjord".into(),
                    artist: "North Atlas".into(),
                    track: Some(1),
                    ..Default::default()
                },
            ),
        ];
        list.sort_by(|a, b| a.compare(b, "fjord", "north atlas"));
        assert_eq!(list.map(|c| c.name), ["t1.flac", "t2.flac", "other.flac"]);
    }
}
