//! Local workspace state. Store references to originals only, never document contents.
use super::{Doc, Kind, State, pdf_view, text_view, viewer};
use serde::{Deserialize, Serialize};
use std::{
    collections::{VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Tab {
    pub(super) path: PathBuf,
    #[serde(flatten)]
    view: View,
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
struct View {
    #[serde(skip_serializing_if = "Option::is_none")]
    pdf: Option<pdf_view::Preferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<viewer::ImagePreferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    editor: Option<text_view::Preferences>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rate: Option<f32>,
    page: usize,
    fraction: f32,
    #[serde(default)]
    seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    playback: Option<VideoPreferences>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct VideoPreferences {
    languages: [String; 2],
    delay: i32,
    auto: Option<bool>,
}

// The tab list contains paths. For closed files keep only display and playback
// preferences under a path fingerprint, never paths, content, or remote URLs.
const MAX_REMEMBERED: usize = 64;

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub(super) struct Remembered(VecDeque<(u64, View)>);

fn file_key(path: &Path) -> u64 {
    let mut key = DefaultHasher::new();
    path.hash(&mut key);
    key.finish()
}

impl Remembered {
    pub(super) fn remember(&mut self, tab: &Tab) {
        let key = file_key(&tab.path);
        self.0.retain(|(other, _)| *other != key);
        self.0.push_front((key, tab.view.clone()));
        self.0.truncate(MAX_REMEMBERED);
    }

    pub(super) fn apply(&self, doc: &mut Doc) {
        if self.0.is_empty() || doc.video.remote() {
            return;
        }
        let Some(path) = doc
            .path
            .as_ref()
            .and_then(|path| std::path::absolute(path).ok())
        else {
            return;
        };
        let key = file_key(&path);
        if let Some((_, view)) = self.0.iter().find(|(other, _)| *other == key) {
            view.resume(doc);
            // A fresh song selection starts at the beginning. Reopening an
            // existing tab or restoring the workspace keeps the playhead.
            if doc.kind() == Kind::Audio {
                doc.time = 0.;
                doc.resume_paused = false;
            }
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
struct Preferences {
    light: bool,
    #[serde(default = "default_font_scale")]
    font_scale: f32,
    volume: f32,
    muted: bool,
    remaining: bool,
    waveform: bool,
    queue_hidden: bool,
}

fn default_font_scale() -> f32 {
    1.
}

impl Preferences {
    fn capture(s: &State) -> Self {
        Self {
            light: s.light,
            font_scale: s.font_scale,
            volume: s.player.volume,
            muted: s.player.muted,
            remaining: s.player.remaining,
            waveform: s.player.waveform,
            queue_hidden: s.player.queue_hidden,
        }
    }
    fn apply(self, s: &mut State) {
        s.light = self.light;
        s.font_scale = self.font_scale.clamp(0.7, 2.);
        s.player.volume = self.volume.clamp(0., 1.);
        s.player.muted = self.muted;
        s.player.remaining = self.remaining;
        s.player.waveform = self.waveform;
        s.player.queue_hidden = self.queue_hidden;
    }
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct Session {
    #[serde(default)]
    preferences: Option<Preferences>,
    #[serde(default)]
    remembered: Remembered,
    tabs: Vec<Tab>,
    active: Option<usize>,
    #[serde(default)]
    audio_tabs: Option<bool>,
}

fn location() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))?;
    let dir = if cfg!(feature = "dev") {
        "filesmith-dev/session.json"
    } else {
        "filesmith/session.json"
    };
    Some(base.join(dir))
}

impl Tab {
    pub(super) fn capture(d: &super::Doc) -> Option<Self> {
        if d.video.remote() {
            return None;
        }
        let path = std::path::absolute(d.path.as_ref()?).ok()?;
        Some(Self {
            path,
            view: View::capture(d),
        })
    }

    pub(super) fn resume(&self, doc: &mut Doc) {
        self.view.resume(doc);
    }
}

impl View {
    fn capture(d: &Doc) -> Self {
        // A restored tab may never have been selected or loaded.
        let (page, fraction) = d.pdf_resume.filter(|_| d.loading).unwrap_or_else(|| {
            let page = d
                .data
                .pages
                .get(d.pdf_anchor_page)
                .map_or(0, |p| p.0.saturating_sub(1) as usize);
            (page, d.pdf_anchor_frac)
        });
        Self {
            pdf: (d.kind() == Kind::Pdf).then(|| pdf_view::Preferences::capture(d)),
            image: (d.kind() == Kind::Image).then(|| viewer::ImagePreferences::capture(d)),
            editor: (d.kind() == Kind::Text).then(|| {
                d.editor_resume
                    .clone()
                    .unwrap_or_else(|| text_view::Preferences::capture(d))
            }),
            rate: matches!(d.kind(), Kind::Video | Kind::Audio).then_some(d.playback_rate),
            page,
            fraction,
            playback: (d.kind() == Kind::Video).then(|| VideoPreferences {
                languages: d.video.languages.clone(),
                delay: d.video.delay,
                auto: (!d.video.items.is_empty() || d.video.saved_auto.is_some())
                    .then_some(d.video.saved_auto.unwrap_or(d.video.auto)),
            }),
            seconds: if d.data.duration() > 0. && d.data.duration() - d.time < 1. {
                0.
            } else {
                d.time
            },
        }
    }
    fn resume(&self, doc: &mut Doc) {
        if doc.kind() == Kind::Text {
            doc.editor_resume = self.editor.clone();
        }
        if doc.kind() == Kind::Image
            && let Some(image) = &self.image
        {
            image.apply(doc);
        }
        if doc.kind() == Kind::Video {
            // Start playback from the beginning and surface a smooth resume prompt
            // plus a scrubber marker for the last left position.
            let saved = self.seconds.max(0.);
            doc.time = 0.;
            doc.video.resume_at = (saved >= 5.).then_some(saved);
            doc.video.resume_dismissed = false;
            doc.video.resume_hide_at = None;
            doc.playback_rate = self.rate.unwrap_or(1.).clamp(0.25, 4.);
            doc.resume_paused = false;
        } else if doc.kind() == Kind::Audio {
            doc.time = self.seconds.max(0.);
            doc.playback_rate = self.rate.unwrap_or(1.).clamp(0.25, 4.);
            // Restoring a background music queue alone must not start audio.
            doc.resume_paused = true;
        }
        if doc.kind() == Kind::Video
            && let Some(pref) = &self.playback
        {
            doc.video.languages = pref.languages.clone();
            doc.video.delay = pref.delay.clamp(-6000, 6000);
            doc.video.saved_auto = pref.auto;
        }
        if doc.kind() == Kind::Pdf {
            doc.pdf_resume = Some((self.page, self.fraction.clamp(0., 1.)));
            if let Some(pdf) = &self.pdf {
                pdf.apply(doc);
            }
        }
    }
}

impl Session {
    fn capture(s: &State) -> Self {
        let mut result = Self {
            preferences: Some(Preferences::capture(s)),
            remembered: s.remembered.clone(),
            audio_tabs: Some(s.audio_tabs),
            ..Self::default()
        };
        for (i, d) in s.docs.iter().enumerate() {
            let Some(tab) = Tab::capture(d) else { continue };
            if s.active == Some(i) {
                result.active = Some(result.tabs.len());
            }
            result.tabs.push(tab);
        }
        result
    }

    fn save(&self, file: &Path) -> io::Result<()> {
        let dir = file.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.persist(file)?;
        Ok(())
    }

    fn restore(self, s: &mut State) {
        if let Some(pref) = self.preferences {
            pref.apply(s);
        }
        s.remembered = self.remembered;
        s.remembered.0.truncate(MAX_REMEMBERED);
        s.restoring = true;
        let mut active = None;
        for (i, tab) in self.tabs.into_iter().enumerate() {
            let index = s.docs.len();
            s.receive(std::slice::from_ref(&tab.path));
            let Some(doc) = s.docs.get_mut(index) else {
                continue;
            };
            tab.resume(doc);
            if self.active == Some(i) {
                active = Some(index);
            }
        }
        s.active = if s.docs.is_empty() {
            None
        } else {
            Some(active.unwrap_or(0))
        };
        s.audio_tabs = self.audio_tabs.unwrap_or(true)
            && s.docs.iter().filter(|d| d.kind() == Kind::Audio).count() > 1;
        s.message.clear();
        s.restoring = false;
        // The launch arguments may select a different tab. Activate only the final one.
    }
}

pub fn restore(s: &mut State) {
    if rune::is_headless() {
        return;
    }
    if let Some(session) = location()
        .and_then(|p| fs::read(p).ok())
        .and_then(|v| serde_json::from_slice::<Session>(&v).ok())
    {
        session.restore(s);
    }
}

pub fn shutdown(s: &mut State, _: &mut rune::Tx) {
    if s.handle.take().is_none() {
        return;
    }
    s.stop_playback();
    if !rune::is_headless()
        && let Some(file) = location()
        && let Err(err) = Session::capture(s).save(&file)
    {
        eprintln!("Filesmith: could not save session: {err}");
    }
    s.docs.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_links_never_reach_session_or_closed_history() {
        let mut s = State::empty();
        s.open_external(&[PathBuf::from(
            "https://user:secret@media.test/movie.mp4?token=private",
        )]);
        assert_eq!(s.doc().unwrap().source_name(), "media.test");
        assert_eq!(
            s.doc().unwrap().video.url.as_deref(),
            Some("https://user:secret@media.test/movie.mp4?token=private")
        );
        assert!(Session::capture(&s).tabs.is_empty());
        s.close_tab(0);
        assert!(s.closed.is_empty());
    }

    fn restart(s: &State) -> State {
        let bytes = serde_json::to_vec(&Session::capture(s)).unwrap();
        let mut restored = State::empty();
        serde_json::from_slice::<Session>(&bytes)
            .unwrap()
            .restore(&mut restored);
        restored
    }

    #[test]
    fn closed_files_remember_their_views_without_exposing_filenames_or_opening_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("private-photo.png");
        let b = dir.path().join("book.pdf");
        fs::write(&a, []).unwrap();
        fs::write(&b, []).unwrap();
        let mut s = State::empty();
        s.receive(&[a.clone(), b.clone()]);
        s.docs[0].view_zoom = 2.5;
        s.docs[0].view_pan = [100., -320.];
        s.docs[0].view_rotation = 3;
        s.docs[1].pdf_fit_mode = crate::PdfFitMode::Custom(1.75);
        s.docs[1].pdf_resume = Some((11, 0.625));
        s.docs[1].pdf_rotation = 1;
        s.docs[1].pdf_sidebar_open = true;
        s.close_matching_now(0, |_| true);
        let saved = serde_json::to_string(&Session::capture(&s)).unwrap();
        assert!(!saved.contains("private-photo"));
        let mut re = restart(&s);
        assert!(re.docs.is_empty() && re.closed.is_empty());
        re.open_external(&[b, a]);
        let re = restart(&re); // Unloaded background tabs retain all state.
        let pdf = &re.docs[0];
        assert_eq!(pdf.pdf_fit_mode, crate::PdfFitMode::Custom(1.75));
        assert_eq!(pdf.pdf_rotation, 1);
        assert_eq!(pdf.pdf_resume, Some((11, 0.625)));
        assert!(pdf.pdf_sidebar_open);
        let image = &re.docs[1];
        assert_eq!(image.view_zoom, 2.5);
        assert_eq!(image.view_rotation, 3);
        assert_eq!(image.view_pan, [100., -320.]);
    }

    #[test]
    fn large_files_restore_scroll_without_storing_the_buffer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        fs::write(&path, []).unwrap();
        let mut s = State::empty();
        s.receive(&[path]);
        let mut large =
            crate::large_text::LargeDoc::from_string("private text".repeat(125000), None);
        large.scroll_y = 1234.;
        s.doc_mut().unwrap().large_doc = Some(large);
        assert!(
            !serde_json::to_string(&Session::capture(&s))
                .unwrap()
                .contains("private text")
        );
        let mut re = restart(&s);
        let doc = re.doc_mut().unwrap();
        doc.large_doc = Some(crate::large_text::LargeDoc::from_string(
            "line\n".repeat(250000),
            None,
        ));
        doc.editor_resume.take().unwrap().apply(doc);
        assert_eq!(doc.large_doc.as_ref().unwrap().scroll_y, 1234.);
    }

    #[test]
    fn player_and_appearance_survive_with_no_tabs_and_rates_stay_per_file() {
        let mut s = State::empty();
        s.light = true;
        s.font_scale = 1.4;
        s.player.volume = 0.27;
        s.player.muted = true;
        s.player.remaining = true;
        s.player.waveform = true;
        s.player.queue_hidden = true;
        let clip = crate::engine::resolve_sample("ridge-clip.mp4").unwrap();
        let song = crate::engine::resolve_sample("afterglow.flac").unwrap();
        s.append_files(&[clip.clone(), song.clone()]);
        s.docs[0].time = 1.5;
        s.docs[0].playback_rate = 1.75;
        s.docs[0].video.delay = -5;
        s.docs[1].time = 2.;
        s.active = Some(0);
        s.close_tab(1);
        s.close_tab(0);
        let mut restored = restart(&s);
        assert!(restored.light && restored.player.waveform && restored.player.queue_hidden);
        assert!(restored.player.remaining && restored.player.muted);
        assert_eq!(restored.font_scale, 1.4);
        assert_eq!(restored.player.volume, 0.27);
        restored.append_files(&[song, clip]);
        assert_eq!(
            (restored.docs[0].time, restored.docs[0].playback_rate),
            (0., 1.)
        );
        assert_eq!(
            (restored.docs[1].time, restored.docs[1].playback_rate),
            (0., 1.75)
        );
        assert_eq!(restored.docs[1].video.resume_at, None);
        assert_eq!(restored.docs[1].video.delay, -5);
    }

    #[test]
    fn recent_preferences_are_bounded_and_latest_close_wins() {
        let mut recent = Remembered::default();
        for n in 0..MAX_REMEMBERED + 3 {
            recent.remember(&Tab {
                path: PathBuf::from(format!("/{n}.jpg")),
                view: View::default(),
            });
        }
        let mut d = State::make_doc(1, Some(PathBuf::from("/3.jpg")), String::new(), Kind::Image);
        d.view_zoom = 1.5;
        recent.remember(&Tab::capture(&d).unwrap());
        assert_eq!(recent.0.len(), MAX_REMEMBERED);
        d.view_zoom = 0.;
        recent.apply(&mut d);
        assert_eq!(d.view_zoom, 1.5);
    }

    #[test]
    fn session_keeps_active_duplicate_and_order_across_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let paths =
            ["first.pdf", "missing.pdf", "other.txt", "first.pdf"].map(|p| dir.path().join(p));
        for p in &paths {
            fs::write(p, b"").unwrap();
        }
        let mut state = State::new();
        state.receive(&paths);
        state.select_tab(3);
        state.docs[3].data.pages = vec![(8, 0)];
        state.docs[3].pdf_anchor_frac = 0.42;
        let file = dir.path().join("session.json");
        Session::capture(&state).save(&file).unwrap();
        fs::remove_file(&paths[1]).unwrap();
        let mut restored = State::new();
        serde_json::from_slice::<Session>(&fs::read(&file).unwrap())
            .unwrap()
            .restore(&mut restored);
        assert_eq!(restored.active, Some(2));
        assert_eq!(
            restored
                .docs
                .iter()
                .filter_map(|d| d.path.as_ref())
                .collect::<Vec<_>>(),
            [&paths[0], &paths[2], &paths[3]]
        );
        assert_eq!(restored.doc().unwrap().pdf_resume, Some((7, 0.42)));
        restored.docs.clear();
        Session::capture(&restored).save(&file).unwrap();
        assert!(
            serde_json::from_slice::<Session>(&fs::read(file).unwrap())
                .unwrap()
                .tabs
                .is_empty()
        );
    }
}

#[cfg(test)]
#[test]
fn inactive_media_remembers_position_and_old_sessions_still_open() {
    let mut s = State::new();
    let path = crate::engine::resolve_sample("ridge-clip.mp4").unwrap();
    s.receive(&[path.clone()]);
    s.doc_mut().unwrap().time = 42.5;
    let mut restored = State::new();
    Session::capture(&s).restore(&mut restored);
    // Videos start at 0.0 and offer the last left time via resume_at notification + marker.
    assert_eq!(restored.doc().unwrap().time, 0.0);
    assert_eq!(restored.doc().unwrap().video.resume_at, Some(42.5));
    assert!(!restored.doc().unwrap().video.resume_dismissed);
    assert!(!restored.doc().unwrap().resume_paused);
    // Short positions (< 5s) don't trigger a resume prompt.
    s.doc_mut().unwrap().time = 2.5;
    let mut short = State::new();
    Session::capture(&s).restore(&mut short);
    assert_eq!(short.doc().unwrap().time, 0.0);
    assert_eq!(short.doc().unwrap().video.resume_at, None);
    let mut audio = State::new();
    audio.receive(&[crate::engine::resolve_sample("afterglow.flac").unwrap()]);
    let mut restored_audio = State::new();
    Session::capture(&audio).restore(&mut restored_audio);
    assert!(restored_audio.doc().unwrap().resume_paused);
    let old =
        serde_json::json!({"tabs":[{"path":path,"page":0,"fraction":0.}],"active":0,"batch":true});
    assert_eq!(
        serde_json::from_value::<Session>(old).unwrap().tabs[0]
            .view
            .seconds,
        0.
    );
}
