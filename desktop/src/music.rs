//! Read local tags independently of playback. Only the current track keeps a
//! display-sized cover, even when a whole album is opened at once.
use super::*;
use image::{DynamicImage, ImageReader, Rgba};
use lofty::{
    file::{AudioFile, TaggedFileExt},
    picture::PictureType,
    tag::Accessor,
};
use std::{hash::BuildHasher, io::Cursor, path::Path};

mod folder;
pub use folder::Folder;
pub(crate) use folder::natural;

struct TabQueueCache {
    shuffle_key: Option<(u64, u64)>,
    entries: Vec<(usize, u64)>,
    order: Arc<[usize]>,
}

thread_local! {
    static TAB_QUEUE_CACHE: std::cell::RefCell<Option<TabQueueCache>> = const { std::cell::RefCell::new(None) };
}

#[derive(Default, Clone)]
pub struct Song {
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub album_artist: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub thumb: Option<Pixels>,
    pub art: Option<Pixels>,
    pub backdrop: Option<Pixels>,
}
impl Doc {
    pub fn song_title(&self) -> String {
        self.song
            .as_ref()
            .filter(|song| !song.title.is_empty())
            .map(|song| song.title.clone())
            .unwrap_or_else(|| self.stem())
    }
    pub fn song_credit(&self) -> String {
        let info = &self.data.info;
        if let Some(song) = &self.song {
            let credit = [song.artist.as_str(), song.album.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" — ");
            if !credit.is_empty() {
                return credit;
            }
        }
        let mut parts = vec![
            self.path
                .as_ref()
                .map(|p| engine::extension(p).to_uppercase())
                .unwrap_or_default(),
        ];
        if info.sample_rate > 0 {
            parts.push(format!("{} kHz", info.sample_rate as f32 / 1000.));
        }
        match info.channels {
            1 => parts.push("Mono".into()),
            2 => parts.push("Stereo".into()),
            n if n > 2 => parts.push(format!("{n} channels")),
            _ => {}
        }
        parts.join(" · ")
    }
}

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}
fn folder_art(path: &Path) -> Option<DynamicImage> {
    const STEMS: &[&str] = &["cover", "folder", "front", "album"];
    const EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];
    let dir = path.parent()?;
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let file = entry.path();
        let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(ext) = file.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let Some(stem_rank) = STEMS.iter().position(|s| stem.eq_ignore_ascii_case(s)) else {
            continue;
        };
        let Some(ext_rank) = EXTS.iter().position(|e| ext.eq_ignore_ascii_case(e)) else {
            continue;
        };
        let Ok(stat) = file.symlink_metadata() else {
            continue;
        };
        if !stat.is_file() || stat.len() > 16 * 1024 * 1024 {
            continue;
        }
        candidates.push((stem_rank, ext_rank, file));
    }
    candidates.sort_by_key(|(sr, er, _)| (*sr, *er));
    candidates
        .into_iter()
        .find_map(|(_, _, file)| decode(&std::fs::read(file).ok()?))
}

// Sample the sleeve once. A low resolution texture keeps the background soft
// at any window size without a live blur or repeated image processing.
fn backdrop(cover: &DynamicImage) -> image::RgbaImage {
    let sample = cover
        .resize_exact(32, 32, image::imageops::FilterType::Triangle)
        .to_rgba8();
    // Borrow some colour from the most chromatic parts of the sleeve. A
    // bright sky or a white border should not wash out the toolbar above it.
    let mut tint = [0.; 3];
    let mut total = 0.;
    for p in sample.pixels() {
        let [r, g, b, a] = p.0;
        let chroma = (r.max(g).max(b) - r.min(g).min(b)) as f32;
        let weight = (1. + chroma * chroma) * a as f32;
        for (sum, c) in tint.iter_mut().zip([r, g, b]) {
            *sum += weight * c as f32;
        }
        total += weight;
    }
    let tint = tint.map(|c| c / total.max(1.));
    let mut pixels = image::imageops::blur(&sample, 6.);
    for (x, y, p) in pixels.enumerate_pixels_mut() {
        let [r, g, b, a] = p.0;
        let fy = y as f32 / 31.;
        let fx = x as f32 / 31.;
        let glow = (1. - ((fx - 0.45).powi(2) + (fy - 0.36).powi(2)).sqrt() * 1.45).max(0.);
        let local = 0.52 * a as f32 / 255.;
        let rgb = [r, g, b].map(|v| v as f32 * local);
        let rgb: [f32; 3] = std::array::from_fn(|i| rgb[i] + tint[i] * (1. - local));
        let mean = rgb.iter().sum::<f32>() / 3.;
        // Compress highlights together to preserve hue. Leave headroom for
        // white queue text even inside a selected or hovered row.
        let gain = (1. - fy * 0.65) * 0.78 / (1. + mean / 80.);
        let value = |i: usize, lift: f32| {
            let channel = mean + (rgb[i] - mean) * 1.85;
            (9. + lift * glow + channel * gain).clamp(8., 78.) as u8
        };
        *p = Rgba([value(0, 17.), value(1, 17.), value(2, 23.), 255]);
    }
    pixels
}

// Untagged recordings still get an identifiable sleeve, without invented tags.
fn record() -> DynamicImage {
    image::load_from_memory(include_bytes!("../art/record.webp")).expect("bundled record sleeve")
}

fn read(path: &Path, active: bool) -> Song {
    let mut song = Song::default();
    let mut picture = None;
    if let Ok(file) = lofty::read_from_path(path) {
        song = folder::tags(&file);
        let pics = || file.tags().iter().flat_map(|t| t.pictures());
        picture = pics()
            .filter(|p| p.pic_type() == PictureType::CoverFront)
            .chain(pics().filter(|p| p.pic_type() != PictureType::CoverFront))
            .take(4)
            .find_map(|p| decode(p.data()));
    }
    let cover = picture.or_else(|| folder_art(path));
    if let Some(im) = &cover {
        let thumb = im.thumbnail(96, 96);
        song.backdrop = Some(px_from_rgba(backdrop(&thumb)).0);
        song.thumb = Some(px_from_rgba(thumb.into_rgba8()).0);
    }
    if active {
        let cover = cover.unwrap_or_else(record);
        let scaled = cover.thumbnail(880, 880);
        song.backdrop
            .get_or_insert_with(|| px_from_rgba(backdrop(&scaled)).0);
        song.art = Some(px_from_rgba(scaled.into_rgba8()).0);
    }
    song
}

impl State {
    pub fn read_songs(&mut self) {
        self.scan_folder();
        if self.reading_song {
            return;
        }
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let Some(current) = self
            .doc()
            .filter(|d| d.kind() == Kind::Audio && !d.video.remote())
        else {
            return;
        };
        let next = if current.song.as_ref().is_none_or(|m| m.art.is_none()) {
            current
        } else if !self.audio_tabs {
            return;
        } else if let Some(next) = self
            .docs
            .iter()
            .find(|d| d.kind() == Kind::Audio && d.song.is_none())
        {
            next
        } else {
            return;
        };
        let (id, active) = (next.id, next.id == current.id);
        let Some(path) = next.path.clone() else {
            return;
        };
        self.reading_song = rune::task::spawn_background("audio tags", move || {
            let mut song = read(&path, active);
            handle.update(move |s: &mut State, tx| {
                s.reading_song = false;
                if s.doc().is_none_or(|d| d.id != id) {
                    song.art = None;
                }
                if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                    if d.loading {
                        d.data.info.duration = song.duration;
                    }
                    d.song = Some(song);
                }
                s.read_songs();
                tx.animated();
            });
        })
        .is_ok();
    }

    // Queue order is independent of the visible tab order. The playing track
    // stays first when shuffle is turned on, and each other item plays once.
    pub fn queue_id(&self, index: usize) -> Option<u64> {
        if let Some(folder) = self.folder_queue() {
            Some(folder.tracks.get(index)?.id)
        } else {
            Some(self.docs.get(index)?.id)
        }
    }
    pub fn queue_current(&self) -> Option<usize> {
        self.folder_queue().map(|f| f.current).or(self.active)
    }
    pub fn queue_selected(&self) -> Option<u64> {
        self.queue_id(self.queue_current()?)
    }
    pub fn queue(&self) -> Arc<[usize]> {
        if let Some(folder) = self.folder_queue() {
            return folder.order(self.shuffle.as_ref());
        }
        // Do not briefly play unrelated tabs while the folder is indexing.
        if !self.audio_tabs && self.doc().is_some_and(|d| d.folder.is_some()) {
            return self.active.into_iter().collect();
        }
        let shuffle_key = self
            .shuffle
            .as_ref()
            .map(|(first, seed)| (*first, seed.hash_one(*first)));
        let cached = TAB_QUEUE_CACHE.with(|cell| {
            let borrow = cell.borrow();
            let entry = borrow.as_ref()?;
            if entry.shuffle_key != shuffle_key {
                return None;
            }
            let current = self
                .docs
                .iter()
                .enumerate()
                .filter_map(|(i, d)| (d.kind() == Kind::Audio).then_some((i, d.id)));
            current
                .eq(entry.entries.iter().copied())
                .then(|| entry.order.clone())
        });
        if let Some(order) = cached {
            return order;
        }
        let entries: Vec<_> = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| (d.kind() == Kind::Audio).then_some((i, d.id)))
            .collect();
        let mut order: Vec<_> = entries.iter().map(|&(i, _)| i).collect();
        if let Some((first, seed)) = &self.shuffle {
            order.sort_by_cached_key(|&i| {
                let id = self.docs[i].id;
                (id != *first, seed.hash_one(id))
            });
        }
        let order: Arc<[usize]> = order.into();
        TAB_QUEUE_CACHE.with(|cell| {
            *cell.borrow_mut() = Some(TabQueueCache {
                shuffle_key,
                entries,
                order: order.clone(),
            });
        });
        order
    }
    pub fn play_song(&mut self, index: usize, tx: &mut Tx) {
        if self.folder_queue().is_some() {
            self.play_neighbor(index, tx);
            return;
        }
        if self.active == Some(index)
            || self.docs.get(index).is_none_or(|d| d.kind() != Kind::Audio)
        {
            return;
        }
        self.docs[index].time = 0.;
        self.docs[index].resume_paused = false;
        self.select_tab(index);
        self.reveal(tx);
        tx.scroll_into_view(format!("song-{}", self.docs[index].id));
    }
    pub fn step_song(&mut self, forward: bool, wrap: bool, tx: &mut Tx) -> bool {
        let order = self.queue();
        let current = self.queue_current();
        let Some(pos) = order.iter().position(|i| Some(*i) == current) else {
            return false;
        };
        if order.len() < 2 || (!wrap && pos + 1 == order.len()) {
            return false;
        }
        let next = if forward {
            (pos + 1) % order.len()
        } else {
            (pos + order.len() - 1) % order.len()
        };
        self.play_song(order[next], tx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::{
        config::WriteOptions,
        picture::{MimeType, Picture},
        prelude::TagExt,
        tag::{Tag, TagType},
    };

    #[test]
    fn backdrop_preserves_hue_and_limits_bright_sleeves() {
        let solid = |rgba| {
            backdrop(&DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                48,
                64,
                Rgba(rgba),
            )))
        };
        let pale = solid([255; 4]);
        assert!(pale.pixels().all(|p| p.0[..3].iter().all(|v| *v <= 78)));
        let blue = solid([35, 45, 200, 255]);
        let [r, g, b, _] = blue.get_pixel(16, 10).0;
        assert!(b > g && b > r);
        assert!(blue.get_pixel(16, 31)[2] < b);
        assert_eq!(solid([255, 0, 0, 0]), solid([0, 0, 255, 0]));
    }

    #[test]
    fn flac_tags_cover_and_waveform_coexist() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("track.FLAC");
        assert_eq!(Kind::of(&path).unwrap(), Kind::Audio);
        std::fs::copy(engine::resolve_sample("afterglow.flac").unwrap(), &path).unwrap();
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.set_title("Nightfall".into());
        tag.set_artist("Artist".into());
        tag.set_album("Twilight".into());
        tag.push_picture(
            Picture::unchecked(include_bytes!("../art/app-icon.png").to_vec())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Png)
                .build(),
        );
        tag.save_to_path(&path, WriteOptions::default()).unwrap();
        let queued = read(&path, false);
        assert!(queued.thumb.is_some() && queued.art.is_none());
        assert!(queued.duration > 0.);
        let current = read(&path, true);
        assert_eq!(
            (
                current.title.as_str(),
                current.artist.as_str(),
                current.album.as_str()
            ),
            ("Nightfall", "Artist", "Twilight")
        );
        assert!(current.thumb.is_some() && current.art.is_some());
        assert_eq!(media::waveform(&path).unwrap().dimensions(), (1400, 320));
    }
    #[test]
    fn folder_cover_and_broken_art_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.flac");
        std::fs::copy(engine::resolve_sample("afterglow.flac").unwrap(), &path).unwrap();
        let cover = dir.path().join("cover.png");
        std::fs::write(&cover, b"broken").unwrap();
        let song = read(&path, true);
        assert!(song.thumb.is_none() && song.art.is_some());
        std::fs::write(&cover, include_bytes!("../art/app-icon.png")).unwrap();
        assert!(read(&path, false).thumb.is_some());
        std::fs::remove_file(&cover).unwrap();
        let upper = dir.path().join("ALBUM.PNG");
        std::fs::write(&upper, include_bytes!("../art/app-icon.png")).unwrap();
        assert!(folder_art(&path).is_some());
    }

    #[test]
    fn shuffle_is_stable_and_keeps_non_audio_out() {
        let mut state = State::new();
        for (i, kind) in [
            Kind::Audio,
            Kind::Pdf,
            Kind::Audio,
            Kind::Video,
            Kind::Audio,
        ]
        .into_iter()
        .enumerate()
        {
            state
                .docs
                .push(State::make_doc(i as u64, None, "test".into(), kind));
        }
        assert_eq!(state.queue().as_ref(), [0, 2, 4]);
        state.shuffle = Some((2, std::hash::RandomState::new()));
        let order = state.queue();
        assert_eq!(order[0], 2);
        assert_eq!(order, state.queue());
        let mut order = order.to_vec();
        order.sort();
        assert_eq!(order, [0, 2, 4]);
    }
}
