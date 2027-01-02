#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod archive;
mod archive_view;
mod cinema;
mod close_guard;
mod engine;
mod explorer;
mod feedback;
mod history;
mod icons;
mod large_text;
mod media;
mod music;
mod pdf;
mod pdf_annot;
mod pdf_raster;
mod pdf_scan;
mod pdf_view;
#[cfg(target_os = "linux")]
mod poster;
mod print;
#[cfg(target_os = "linux")]
mod runtime;
mod session;
mod staging;
mod svg_preview;
mod syntax;
mod text_view;
mod ui;
mod updater;
mod viewer;
mod writing;

use engine::{DocumentData, Kind};
use icons::Icons;
use rune::{
    App, AppHandle, AppSpec, Color, Cursor, Cx, Drag, El, Key, Phase, Pixels, ScrollSpec,
    SurfaceFit, TextEdit, Tx, col, el, row, text_input,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use ui::{Theme, color};

const SAMPLES: [(&str, &str, &str, &[u8]); 4] = [
    (
        "fjord-export.png",
        "fjord-export.png",
        "PNG · 12.6 MB",
        include_bytes!("../../public/samples/fjord.webp"),
    ),
    (
        "ridge-clip.mp4",
        "ridge-clip.mp4",
        "MP4 · 2.69 MB",
        include_bytes!("../art/video.png"),
    ),
    (
        "afterglow.flac",
        "afterglow.flac",
        "FLAC · 476 KB",
        include_bytes!("../art/audio.png"),
    ),
    (
        "scan-pack.pdf",
        "scan-pack.pdf",
        "PDF · 1.28 MB",
        include_bytes!("../../public/samples/scan.webp"),
    ),
];
fn picture(bytes: &[u8]) -> Pixels {
    let im = image::load_from_memory(bytes).unwrap().into_rgba8();
    let px = Pixels::new();
    px.set(im.width(), im.height(), im.into_raw());
    px
}

fn px_from_rgba(im: image::RgbaImage) -> (Pixels, u32, u32) {
    let (w, h) = im.dimensions();
    let px = Pixels::new();
    px.set(w, h, im.into_raw());
    (px, w, h)
}

fn file_stem_of(path: &PathBuf) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "file".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum PdfViewMode {
    Read,
    Reflow,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum PdfSideTab {
    Pages,
    Outline,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum PdfFitMode {
    Width,
    Page,
    Grid(usize),
    Custom(f32),
}

// Only the UI owns the plan. Workers receive one immutable render at a time,
// so a scroll replaces all queued work without locking or parking any threads.
#[derive(Default)]
struct PdfQueue {
    pending: VecDeque<(u32, u8, u32)>,
    active: HashMap<(u32, u8), u32>,
}

impl PdfQueue {
    fn replace(&mut self, jobs: Vec<(u32, u8, u32)>) {
        self.pending = jobs
            .into_iter()
            .filter(|&(n, r, w)| self.active.get(&(n, r)).is_none_or(|&active| active < w))
            .collect();
    }

    fn take(&mut self) -> Option<(u32, u8, u32)> {
        let i = self
            .pending
            .iter()
            .position(|&(n, r, _)| !self.active.contains_key(&(n, r)))?;
        let job = self.pending.remove(i)?;
        self.active.insert((job.0, job.1), job.2);
        Some(job)
    }
}

const INITIAL_WINDOW: (f32, f32) = (1340., 840.);
const MAX_CACHED_PDF_PAGES: usize = 9;

fn insert_pdf_page_render(d: &mut Doc, key: (u32, u8), px: Pixels, w: u32) {
    let was_stale = d.pdf_stale_pages.remove(&key);
    let existing_w = d.pdf_page_renders.get(&key).map(|e| e.1).unwrap_or(0);
    if was_stale || w >= existing_w {
        // Layout uses the original PDF boxes. Raster rounding must not move the scroll anchor.
        d.pdf_page_renders.insert(key, (px, w));
    }
    d.pdf_render_lru.retain(|k| *k != key);
    d.pdf_render_lru.push_back(key);
    while d.pdf_page_renders.len() > MAX_CACHED_PDF_PAGES {
        // Grid focus can remain on a selected page far outside the viewport.
        let center = if pdf_view::grid_columns(d) >= 2 { d.pdf_anchor_page } else { d.page };
        let keep_keys = &d.data.pages[center.saturating_sub(2).min(d.data.pages.len())
            ..(center + 3).min(d.data.pages.len())];
        let evict = d.pdf_render_lru.iter().position(|k| !keep_keys.contains(k));
        if let Some(ei) = evict {
            if let Some(old_key) = d.pdf_render_lru.remove(ei) {
                d.pdf_page_renders.remove(&old_key);
            }
        } else {
            break;
        }
    }
}

mod images;
mod mpv;
mod pdf_text;
mod tabs;
#[cfg(target_os = "linux")]
mod tiles;
struct Doc {
    video: cinema::Video,
    pdf_rotation: u8,
    pdf_scroll: [f32; 2],
    #[cfg(target_os = "linux")]
    tiles: tiles::Cache,
    offsets: pdf_view::LayoutCache,
    tracks: [String; 2],
    external_sub: Option<PathBuf>,
    available_tracks: Vec<mpv::Track>,
    song: Option<music::Song>,
    folder: Option<music::Folder>,
    wave_done: bool,
    requested: bool,
    wave_requested: bool,
    // Keep signed quarter turns so rotating through zero animates in the requested direction.
    view_rotation: i32,
    view_zoom: f32,
    view_pan: [f32; 2],
    playback_rate: f32,
    resume_paused: bool,
    id: u64,
    path: Option<PathBuf>,
    tab_width: std::cell::OnceCell<f32>,
    stem_input: TextEdit,
    data: DocumentData,
    body: Option<TextEdit>,
    editor_resume: Option<text_view::Preferences>,
    text_meta: Option<text_view::TextMeta>,
    goto_input: Option<TextEdit>,
    large_doc: Option<large_text::LargeDoc>,
    archive: Option<archive_view::ArchiveState>,
    explorer: Option<explorer::Explorer>,
    explorer_open: Option<bool>,
    find_input: TextEdit,
    find_open: bool,
    page: usize,
    pdf_mode: PdfViewMode,
    pdf_side_tab: PdfSideTab,
    pdf_sidebar_open: bool,
    pdf_jump_edit: bool,
    pdf_renderers: pdf_raster::Renderers,
    pdf_scan: Option<Pixels>,
    pdf_fit_mode: PdfFitMode,
    pdf_meta: pdf::PdfMeta,
    pdf_texts: Vec<String>,
    pdf_ratios: Vec<f32>,
    pdf_runs: Vec<Vec<pdf_text::PdfTextRun>>,
    pdf_annots: Option<pdf_annot::PdfAnnotState>,
    pdf_annot_overlays: std::cell::RefCell<pdf_annot::ui::OverlayCache>,
    pdf_page_input: TextEdit,
    pdf_page_renders: BTreeMap<(u32, u8), (Pixels, u32)>,
    pdf_render_lru: VecDeque<(u32, u8)>,
    pdf_stale_pages: HashSet<(u32, u8)>,
    pdf_render_gen: u64,
    pdf_pages_dirty: bool,
    pdf_grid: pdf_view::GridOps,
    pdf_queue: PdfQueue,
    pdf_height: f32,
    pdf_scale: f32,
    pdf_last_stage_w: f32,
    pdf_anchor_page: usize,
    pdf_anchor_frac: f32,
    pdf_pending_scroll: Option<usize>,
    pdf_resume: Option<(usize, f32)>,
    pdf_reflow_progress: Option<f32>,
    pdf_reflow_size: f32,
    thumbs: HashMap<(u32, u8), (Pixels, f32, f32)>,
    thumb_queue: PdfQueue,
    sidebar_start: usize,
    sidebar_offset: f32,
    metadata_requested: bool,
    pdf_provisional: bool,
    pdf_indexing: bool,
    pdf_indexed: bool,
    last_center: usize,
    backwards: bool,
    scrubbing: bool,
    time: f64,
    preview: Option<(Pixels, f32, f32, String)>,
    loading: bool,
    error: Option<String>,
}

impl Doc {
    fn image_orientation(&self) -> u8 {
        self.view_rotation.rem_euclid(4) as u8
    }

    fn show_pdf_result(&self, key: (u32, u8), small: bool) -> bool {
        if self.pdf_mode != PdfViewMode::Read || (small && self.pdf_sidebar_open) {
            return true;
        }
        if small && self.pdf_page_renders.contains_key(&key) {
            return false;
        }
        if pdf_view::grid_columns(self) >= 2 {
            return pdf_view::render_order(self, self.pdf_last_stage_w)
                .into_iter()
                .any(|idx| self.data.pages.get(idx) == Some(&key));
        }
        // Include the viewport on either side of the current page, even if
        // zooming out puts more than two landscape pages on screen.
        let current = self.page.min(self.data.pages.len());
        if self.data.pages.get(current) == Some(&key) {
            return true;
        }
        for direction in [-1isize, 1] {
            let mut span = 0.;
            let mut index = current;
            while span < self.pdf_height {
                let Some(next) = index.checked_add_signed(direction) else {
                    break;
                };
                let Some(&page) = self.data.pages.get(next) else {
                    break;
                };
                if page == key {
                    return true;
                }
                span += pdf_view::page_dimensions(
                    self,
                    page.0,
                    page.1,
                    self.pdf_last_stage_w,
                    self.pdf_height,
                )
                .1;
                index = next;
            }
        }
        false
    }

    fn schedule_thumbs(&mut self) {
        if self.pdf_scan.is_some() {
            return;
        }
        let mut wanted = HashSet::new();
        let mut jobs = Vec::new();
        let grid_cols = pdf_view::grid_columns(self);
        let mut add = |start: usize, count: usize| {
            for &key in self.data.pages.iter().skip(start).take(count) {
                if wanted.insert(key) {
                    let edge = pdf_view::preview_edge(
                        self,
                        key,
                        self.pdf_last_stage_w,
                        self.pdf_height,
                    );
                    // Keep displaying the old image until a larger preview arrives.
                    if self.thumbs.get(&key).is_none_or(|&(_, w, h)| w.max(h) + 1. < edge as f32) {
                        jobs.push((key.0, key.1, edge));
                    }
                }
            }
        };
        if grid_cols >= 2 {
            // Mount only the viewport and its margins. Let the existing thumbnail
            // workers get a few rows ahead, without scheduling more full renders
            // or building offscreen annotation layers.
            let order = pdf_view::render_order(self, self.pdf_last_stage_w);
            for &idx in &order {
                add(idx, 1);
            }
            if let (Some(&first), Some(&last)) = (order.iter().min(), order.iter().max()) {
                let ahead = (4 * grid_cols).min(32);
                for i in 1..=ahead {
                    add(last + i, 1);
                    if let Some(idx) = first.checked_sub(i) {
                        add(idx, 1);
                    }
                }
            }
        } else {
            add(self.page, 1);
            // Cover fast scrolling with cheaper previews ahead of the sharp pages.
            for distance in 1..=8 {
                let before = self.page.checked_sub(distance);
                let after = Some(self.page + distance);
                let (ahead, behind) = if self.backwards {
                    (before, after)
                } else {
                    (after, before)
                };
                if let Some(i) = ahead {
                    add(i, 1);
                }
                if distance <= 3
                    && let Some(i) = behind
                {
                    add(i, 1);
                }
            }
        }
        if self.pdf_sidebar_open {
            add(self.sidebar_start, 12);
            add(self.sidebar_start.saturating_sub(3), 3);
        }
        add(0, 1);
        let max_thumbs = if grid_cols >= 2 { 256 } else { 120 };
        if self.thumbs.len() > max_thumbs {
            // Keep all wanted pages plus the closest cached pages around the current anchor
            // so scrolling back never hits a cache-eviction cliff and flashes placeholders.
            let anchor = if grid_cols >= 2 {
                self.pdf_anchor_page
            } else {
                self.page
            };
            // Scan a bounded neighborhood even in a document with thousands of pages.
            for dist in 0..max_thumbs {
                for idx in [anchor.checked_add(dist), anchor.checked_sub(dist)].into_iter().flatten() {
                    if wanted.len() >= max_thumbs {
                        break;
                    }
                    if let Some(&key) = self.data.pages.get(idx)
                        && self.thumbs.contains_key(&key)
                    {
                        wanted.insert(key);
                    }
                }
                if wanted.len() >= max_thumbs {
                    break;
                }
            }
            self.thumbs.retain(|k, _| wanted.contains(k));
        }
        self.thumb_queue.replace(jobs);
    }

    fn stem(&self) -> String {
        let s = self.stem_input.text.trim();
        if s.is_empty() {
            "untitled".into()
        } else {
            s.to_owned()
        }
    }

    fn kind(&self) -> Kind {
        self.data.kind
    }

    fn explorer_visible(&self, width: f32) -> bool {
        self.explorer.is_some() && self.explorer_open.unwrap_or(width >= 840.)
    }

    fn source_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "New document".into())
    }
}
struct State {
    pending_close: Option<close_guard::Request>,
    print_dialog: Option<print::DialogState>,
    stream_form: Option<cinema::Form>,
    archive_create: Option<archive_view::CreateDialog>,
    restoring: bool,
    starting: bool,
    playback: Option<mpv::Playback>,
    playing: bool,
    reading_song: bool,
    audio_tabs: bool,
    shuffle: Option<(u64, std::hash::RandomState)>,
    generation: u64,
    player: viewer::Player,
    handle: Option<AppHandle<State>>,
    window_w: std::cell::Cell<f32>,
    stage_height: std::cell::Cell<f32>,
    fullscreen: std::cell::Cell<bool>,
    pdf_toolbar: pdf_view::FullscreenToolbar,
    icons: Icons,
    home_art: std::cell::OnceCell<[Pixels; 2]>,
    sample_art: std::cell::OnceCell<Vec<Pixels>>,
    samples_open: bool,
    remembered: session::Remembered,
    closed: VecDeque<tabs::Closed>,
    feedback: Option<feedback::Feedback>,
    docs: Vec<Doc>,
    active: Option<usize>,
    tab_drop: Option<(u64, bool)>,
    tab_menu: Option<tabs::menu::TabMenu>,
    tab_labels: std::cell::OnceCell<tabs::Labels>,
    switcher: Option<tabs::switcher::Switcher>,
    drop_hover: bool,
    next_id: u64,
    pdf_workers: [usize; 2],
    save_confirmation: Option<(u64, f64)>,
    opening_at: Option<f64>,
    opening_label: Option<u64>,
    shortcuts: bool,
    light: bool,
    font_scale: f32,
    message: String,
    updater: updater::Updater,
}

impl State {
    fn empty() -> Self {
        Self {
            pending_close: None,
            print_dialog: None,
            stream_form: None,
            archive_create: None,
            restoring: false,
            starting: false,
            playback: None,
            playing: false,
            reading_song: false,
            audio_tabs: false,
            shuffle: None,
            generation: 0,
            player: Default::default(),
            handle: None,
            window_w: std::cell::Cell::new(INITIAL_WINDOW.0),
            stage_height: std::cell::Cell::new(INITIAL_WINDOW.1),
            fullscreen: std::cell::Cell::new(false),
            pdf_toolbar: Default::default(),
            icons: Icons::empty(),
            home_art: Default::default(),
            sample_art: Default::default(),
            samples_open: false,
            remembered: Default::default(),
            closed: VecDeque::new(),
            feedback: None,
            docs: Vec::new(),
            active: None,
            tab_drop: None,
            tab_menu: None,
            tab_labels: Default::default(),
            switcher: None,
            drop_hover: false,
            next_id: 1,
            pdf_workers: [0; 2],
            save_confirmation: None,
            opening_at: None,
            opening_label: None,
            shortcuts: false,
            light: false,
            font_scale: 1.,
            message: String::new(),
            updater: Default::default(),
        }
    }

    fn new() -> Self {
        Self {
            icons: Icons::load(),
            ..Self::empty()
        }
    }

    fn doc(&self) -> Option<&Doc> {
        self.active.and_then(|i| self.docs.get(i))
    }

    fn doc_mut(&mut self) -> Option<&mut Doc> {
        self.active.and_then(|i| self.docs.get_mut(i))
    }

    fn leave_tab(&mut self) {
        self.save_confirmation = None;
        self.opening_at = None;
        self.opening_label = None;
        self.player.reset_view();
        if let Some(song) = self.doc_mut().and_then(|d| d.song.as_mut()) {
            song.art = None;
        }
        let paused = !self.playing;
        if let Some(d) = self
            .doc_mut()
            .filter(|d| matches!(d.kind(), Kind::Video | Kind::Audio) && !d.loading)
        {
            d.resume_paused = paused;
            d.scrubbing = false;
        }
        self.stop_playback();
        if let Some(d) = self.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
            if !d.loading && d.pdf_mode == PdfViewMode::Read && d.pdf_resume.is_none() {
                d.pdf_resume = Some((d.pdf_anchor_page, d.pdf_anchor_frac));
            }
            d.pdf_queue.pending.clear();
            d.thumb_queue.pending.clear();
            // Preserve the displayed page for an instant switch back, without
            // pinning a full high-DPI prefetch window for every inactive tab.
            let visible = d.data.pages.get(d.page);
            d.pdf_page_renders.retain(|key, _| Some(key) == visible);
            d.pdf_render_lru.retain(|key| Some(key) == visible);
            d.pdf_renderers = Default::default();
            if let Some(ann) = d.pdf_annots.as_mut() {
                ann.release_caches();
            }
            d.pdf_annot_overlays.borrow_mut().clear();
            #[cfg(target_os = "linux")]
            {
                d.tiles = Default::default();
            }
            d.pdf_jump_edit = false;
        }
    }

    fn stop_playback(&mut self) {
        self.generation += 1;
        self.playback = None;
        self.playing = false;
    }
    fn make_doc(id: u64, path: Option<PathBuf>, stem: String, kind: Kind) -> Doc {
        Doc {
            video: Default::default(),
            pdf_rotation: 0,
            pdf_scroll: [0.; 2],
            #[cfg(target_os = "linux")]
            tiles: Default::default(),
            offsets: Default::default(),
            tracks: Default::default(),
            external_sub: None,
            available_tracks: vec![],
            song: None,
            folder: None,
            wave_done: false,
            requested: false,
            wave_requested: false,
            view_rotation: 0,
            view_zoom: 0.,
            view_pan: [0.; 2],
            playback_rate: 1.,
            resume_paused: false,
            id,
            path,
            tab_width: Default::default(),
            stem_input: TextEdit::new(stem),
            data: DocumentData::new(kind),
            body: None,
            editor_resume: None,
            text_meta: None,
            goto_input: None,
            large_doc: None,
            archive: None,
            explorer: None,
            explorer_open: None,
            find_input: TextEdit::new(""),
            find_open: false,
            page: 0,
            pdf_mode: PdfViewMode::Read,
            pdf_side_tab: PdfSideTab::Pages,
            pdf_sidebar_open: false,
            pdf_jump_edit: false,
            pdf_renderers: Default::default(),
            pdf_scan: None,
            pdf_fit_mode: PdfFitMode::Width,
            pdf_meta: pdf::PdfMeta::default(),
            pdf_texts: Vec::new(),
            pdf_ratios: Vec::new(),
            pdf_runs: Vec::new(),
            pdf_annots: None,
            pdf_annot_overlays: Default::default(),
            pdf_page_input: TextEdit::new("1"),
            pdf_page_renders: BTreeMap::new(),
            pdf_render_lru: VecDeque::new(),
            pdf_stale_pages: HashSet::new(),
            pdf_render_gen: 0,
            pdf_pages_dirty: false,
            pdf_grid: Default::default(),
            pdf_queue: Default::default(),
            pdf_height: 0.,
            pdf_scale: rune::primary_display_scale().unwrap_or(1.0),
            pdf_last_stage_w: INITIAL_WINDOW.0,
            pdf_anchor_page: 0,
            pdf_anchor_frac: 0.0,
            pdf_pending_scroll: None,
            pdf_resume: None,
            pdf_reflow_progress: None,
            pdf_reflow_size: 14.5,
            thumbs: HashMap::new(),
            thumb_queue: Default::default(),
            sidebar_start: 0,
            sidebar_offset: 0.,
            metadata_requested: false,
            pdf_provisional: false,
            pdf_indexing: false,
            pdf_indexed: false,
            last_center: 0,
            backwards: false,
            scrubbing: false,
            time: 0.0,
            preview: None,
            loading: true,
            error: None,
        }
    }

    fn open_sample(&mut self, index: usize) {
        let Some(&(name, _, _, _)) = SAMPLES.get(index) else {
            return;
        };
        match engine::resolve_sample(name) {
            Ok(path) => self.receive(&[path]),
            Err(e) => self.message = e.to_string(),
        }
    }

    fn handle_launch(&mut self, paths: &[PathBuf], tx: &mut Tx) {
        // Rune leaves activation to the launch handler. open() restores a
        // minimized window and uses the launcher's forwarded token on Linux.
        if let Some(handle) = &self.handle {
            handle.open();
        }
        self.open_external(paths);
        self.reveal(tx);
    }

    fn open_external(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.tab_menu = None;
        for path in paths {
            if cinema::network(path) {
                match cinema::link(path) {
                    Ok((url, name, false)) => self.play_link(url, name, false),
                    Ok((url, _, true)) => self.stream_form = Some(cinema::Form::new(&url, None)),
                    Err(e) => self.message = e.into(),
                }
            } else if engine::extension(path) == "torrent" {
                self.stream_form = Some(cinema::Form::new("", Some(path.clone())));
            }
        }
        let local: Vec<_> = paths
            .iter()
            .filter(|p| !cinema::network(p) && engine::extension(p) != "torrent")
            .cloned()
            .collect();
        let paths = &local;
        if paths.is_empty() {
            return;
        }
        let subtitle = |p: &PathBuf| SUBTITLES.contains(&engine::extension(p).as_str());
        let mut files = Vec::new();
        let mut seen: HashSet<_> = self.docs.iter().filter_map(|d| d.path.as_deref()).collect();
        for path in paths {
            if !subtitle(path) && seen.insert(path.as_path()) {
                files.push(path.clone());
            }
        }
        self.append_files(&files);
        let songs = paths
            .iter()
            .filter(|p| Kind::of(p).ok() == Some(Kind::Audio))
            .count();
        if songs > 0 {
            self.audio_tabs = songs > 1;
            self.shuffle = None;
        }
        if let Some(index) = paths
            .iter()
            .find_map(|p| self.docs.iter().position(|d| d.path.as_ref() == Some(p)))
        {
            // Explicit media opens are play requests, including restored tabs.
            let media = matches!(self.docs[index].kind(), Kind::Video | Kind::Audio);
            let has_player = self.active == Some(index) && self.playback.is_some();
            if media {
                let doc = &mut self.docs[index];
                doc.resume_paused = false;
                if !has_player && doc.data.duration() > 0. && doc.time >= doc.data.duration() - 0.05
                {
                    doc.time = 0.;
                    doc.preview = None;
                    doc.loading = true;
                }
            }
            if media && has_player {
                self.resume_playback();
            } else {
                self.select_tab(index);
            }
        }
        self.read_songs();
        if let Some(path) = paths.iter().find(|p| subtitle(p)) {
            if let Some(d) = self.doc_mut().filter(|d| d.kind() == Kind::Video)
                && path.is_file()
            {
                d.external_sub = Some(path.clone());
                self.player.sub_hidden = false;
                if let Some(play) = &self.playback {
                    play.subtitle(path.clone());
                }
                self.command("set sub-visibility yes");
            } else {
                self.message = "Open a video before adding subtitles.".into();
            }
        }
    }

    fn receive(&mut self, files: &[PathBuf]) {
        let first = self.docs.len();
        self.append_files(files);
        if first < self.docs.len() && !self.restoring {
            self.select_tab(first);
        }
    }
    fn append_files(&mut self, files: &[PathBuf]) {
        self.message.clear();
        for path in files {
            if !path.is_file() {
                self.message = format!("Could not find {}", path.display());
                continue;
            }
            let kind = match Kind::of(path) {
                Ok(k) => k,
                Err(e) => {
                    self.message = e.to_string();
                    continue;
                }
            };
            let id = self.next_id;
            self.next_id += 1;
            self.tab_labels.take();
            let mut doc = Self::make_doc(id, Some(path.clone()), file_stem_of(path), kind);
            if !self.restoring {
                self.remembered.apply(&mut doc);
            }
            self.docs.push(doc);
        }
    }

    // Lazy open keeps selecting a whole folder from starting a decoder for every tab.
    fn activate(&mut self) {
        let Some(d) = self.doc_mut() else { return };
        let id = d.id;
        let kind = d.kind();
        let Some(path) = d.path.clone() else { return };
        match kind {
            Kind::Video | Kind::Audio => {
                if kind == Kind::Video {
                    self.scan_episodes();
                }
                if kind == Kind::Audio && !self.doc().unwrap().video.remote() {
                    self.read_songs();
                    if self.player.waveform {
                        self.request_wave();
                    }
                }
                #[cfg(target_os = "linux")]
                if kind == Kind::Video
                    && !rune::is_headless()
                    && !self.doc().unwrap().video.remote()
                    && mpv::cold()
                    && self.doc().unwrap().time == 0.
                    && let Some(handle) = self.handle.clone()
                {
                    let generation = self.generation;
                    let _ = rune::task::spawn("first video frame", move || {
                        if let Some(im) = crate::poster::first_frame(&path) {
                            let (px, w, h) = px_from_rgba(im);
                            handle.update(move |s: &mut State, tx: &mut Tx| {
                                if s.generation == generation
                                    && let Some(d) = s.doc_mut()
                                    && d.id == id
                                    && d.loading
                                    && d.error.is_none()
                                {
                                    d.preview = Some((px, w as f32, h as f32, String::new()));
                                    tx.instant();
                                }
                            });
                        }
                    });
                }
                if !self.starting {
                    let play = self.doc().is_some_and(|d| !d.resume_paused);
                    mpv::start(self, play);
                }
            }
            _ if d.loading && !d.requested => {
                d.requested = true;
                self.load_doc_async(id, path, kind);
            }
            Kind::Pdf => {
                let w = d.pdf_last_stage_w;
                self.schedule_pdf_pages(id, w);
            }
            _ => {}
        }
    }
    fn request_wave(&mut self) {
        let Some(d) = self.doc_mut() else { return };
        let Some(path) = d.path.clone() else { return };
        let id = d.id;
        if !d.wave_requested {
            d.wave_requested = true;
            if let Some(handle) = self.handle.clone() {
                let _ = rune::task::spawn_background("audio waveform", move || {
                    let result = media::waveform(&path).ok().map(px_from_rgba);
                    handle.update(move |s: &mut State, tx: &mut Tx| {
                        if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                            d.wave_done = true;
                            if let Some((px, w, h)) = result {
                                d.preview = Some((px, w as f32, h as f32, String::new()));
                            }
                            tx.instant();
                        }
                    });
                });
            }
        }
    }
    fn select_tab(&mut self, idx: usize) {
        if idx >= self.docs.len() || self.active == Some(idx) {
            return;
        }
        self.tab_menu = None;
        self.leave_tab();
        self.samples_open = false;
        self.active = Some(idx);
        self.activate();
    }
    fn close_tab(&mut self, idx: usize) {
        let Some(id) = self.docs.get(idx).map(|d| d.id) else {
            return;
        };
        if !close_guard::defer(self, close_guard::Request::One(id)) {
            self.close_now(idx);
        }
    }
    fn close_now(&mut self, idx: usize) {
        let Some(active) = self.active else { return };
        if idx >= self.docs.len() {
            return;
        }
        self.tab_menu = None;
        if active == idx {
            self.leave_tab();
        }
        self.tab_labels.take();
        let closed = self.docs.remove(idx);
        self.feedback = None;
        self.remember_closed(idx, &closed, closed.id);
        self.trim_closed();
        if active == idx {
            self.active = None;
            self.select_tab(idx.min(self.docs.len().saturating_sub(1)));
        } else if idx < active {
            self.active = Some(active - 1);
        }
        if self.docs.iter().filter(|d| d.kind() == Kind::Audio).count() < 2 {
            self.audio_tabs = false;
        }
        self.scan_folder();
    }
    fn load_doc_async(&mut self, id: u64, path: PathBuf, kind: Kind) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let doc = self.doc().unwrap();
        let renderers = doc.pdf_renderers.clone();
        let anchor = doc.pdf_resume.map_or(0, |(page, _)| page);
        let rotation = doc.pdf_rotation;
        let fit = doc.pdf_fit_mode;
        let stage_w = doc.pdf_last_stage_w;
        let scale = doc.pdf_scale;
        let _ = rune::task::spawn("load document", move || {
            let mut loaded =
                engine::load(&path, kind, &renderers, anchor).map_err(|e| e.to_string());
            if rotation != 0
                && let Ok(r) = &mut loaded
            {
                pdf_view::prepare_opening_page(&mut r.data, rotation);
            }
            // Render the opening page at full viewport sharpness on the load
            // worker so the first visible frame is never a blurred placeholder.
            let provisional = loaded.as_ref().is_ok_and(|r| r.pdf_provisional);
            let scan = loaded
                .as_ref()
                .ok()
                .and_then(|r| r.pdf_meta.as_ref())
                .and_then(|meta| pdf_scan::load(&path, &meta.sizes))
                .map(|image| px_from_rgba(image).0);
            let first = loaded
                .as_ref()
                .ok()
                .filter(|r| kind == Kind::Pdf && scan.is_none() && !r.data.pages.is_empty())
                .and_then(|r| {
                    let page = anchor.min(r.data.pages.len() - 1);
                    let key = r.data.pages[page];
                    let (ratio, display_w) = pdf_view::opening_dimensions(
                        r.pdf_ratios[page],
                        key.1,
                        r.pdf_meta.as_ref().and_then(|m| m.sizes.get(page)).copied(),
                        fit,
                        stage_w,
                    );
                    let target_w = pdf::target_render_width(ratio, display_w, scale);
                    renderers
                        .render(&path, key, target_w, false, ratio)
                        .ok()
                        .map(|im| {
                            let (px, w, _) = px_from_rgba(im);
                            (key, px, w)
                        })
                });
            handle.update(move |s: &mut State, tx: &mut Tx| {
                let Some(pos) = s.docs.iter().position(|d| d.id == id) else {
                    return;
                };
                if s.active == Some(pos) {
                    tx.scroll_into_view(format!("tab-{id}"));
                }
                match loaded {
                    Ok(res) => {
                        let is_pdf = res.data.kind == Kind::Pdf;
                        let is_text = res.data.kind == Kind::Text;
                        let d = &mut s.docs[pos];
                        d.data = res.data;
                        d.loading = false;
                        d.error = None;
                        if let Some(text_doc) = res.text_doc {
                            d.body = Some(text_view::build_edit(&text_doc));
                            let mut meta = text_view::TextMeta::from_loaded(&text_doc);
                            if d.path
                                .as_deref()
                                .is_some_and(|p| engine::extension(p) == "svg")
                            {
                                meta.enable_svg(&text_doc.content);
                            }
                            d.text_meta = Some(meta);
                        }
                        if let Some(large_doc) = res.large_doc {
                            d.large_doc = Some(large_doc);
                        }
                        if let Some(archive_idx) = res.archive {
                            d.archive = Some(archive_view::ArchiveState::new(archive_idx));
                        }
                        if let Some(ex) = res.explorer
                            && d.explorer.is_none()
                        {
                            d.explorer = Some(ex);
                        }
                        if is_text {
                            if let Some(pref) = d.editor_resume.take() {
                                pref.apply(d);
                            } else {
                                text_view::snap_visual_caret(d);
                            }
                        }
                        if let Some(pm) = res.pdf_meta {
                            if let Some((page, fraction)) = d.pdf_resume {
                                d.page = page.min(d.data.pages.len().saturating_sub(1));
                                d.pdf_anchor_page = d.page;
                                d.pdf_anchor_frac = fraction;
                            }
                            d.pdf_meta = pm;
                        }
                        if !res.pdf_ratios.is_empty() {
                            d.pdf_ratios = res.pdf_ratios;
                        }

                        if let Some((im, info)) = res.initial_preview {
                            let (px, w, h) = px_from_rgba(im);
                            d.preview = Some((px, w as f32, h as f32, info));
                        }
                        if is_pdf {
                            if scan.is_some() {
                                d.pdf_scan = scan;
                                d.pdf_indexed = true;
                            }
                            if let Some((key, px, w)) = first {
                                insert_pdf_page_render(d, key, px, w);
                            }
                            // on_layout_tx will upgrade if the actual window is larger or higher DPI.
                            d.pdf_provisional = provisional;
                        }
                        if is_text
                            && s.docs[pos].body.is_some()
                            && s.active == Some(pos)
                            && !s.docs[pos].find_open
                            && s.switcher.is_none()
                            && s.stream_form.is_none()
                            && !s.shortcuts
                            && s.tab_menu.is_none()
                            && s.pending_close.is_none()
                        {
                            tx.focus(format!("doc-body-{id}"), false);
                        }
                    }
                    Err(err) => {
                        s.docs[pos].error = Some(err);
                        s.docs[pos].loading = false;
                    }
                }
            });
            if provisional {
                let sizes = renderers.layout(&path, None).unwrap_or_default();
                handle.update(move |s: &mut State, tx: &mut Tx| {
                    let active = s.doc().is_some_and(|d| d.id == id);
                    let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                        return;
                    };
                    d.pdf_provisional = false;
                    if sizes.len() == d.data.pages.len() {
                        for (ratio, &(w, h)) in d.pdf_ratios.iter_mut().zip(&sizes) {
                            *ratio = (w / h).clamp(0.25, 4.);
                        }
                        d.pdf_meta.sizes = sizes;
                        d.offsets.take();
                    }
                    if active && d.pdf_height > 0. && d.pdf_mode == PdfViewMode::Read {
                        let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
                        pdf_view::restore_pdf_anchor(s, w, h, tx);
                    }
                });
            }
        });
    }
    fn inspect_pdf(&mut self) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let Some(d) = self.doc_mut() else { return };
        if d.metadata_requested || !d.pdf_meta.version.is_empty() {
            return;
        }
        let id = d.id;
        let Some(path) = d.path.clone() else { return };
        d.metadata_requested = rune::task::spawn_background("PDF outline", move || {
            if let Ok((_, _, mut meta)) = pdf::inspect(&path) {
                handle.update(move |s: &mut State, _: &mut Tx| {
                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                        std::mem::swap(&mut meta.sizes, &mut d.pdf_meta.sizes);
                        d.pdf_meta = meta;
                    }
                });
            }
        })
        .is_ok();
    }
    fn index_pdf(&mut self, id: u64) {
        let Some(d) = self.docs.iter_mut().find(|d| d.id == id) else {
            return;
        };
        if d.pdf_indexed || d.pdf_indexing || d.loading || d.kind() != Kind::Pdf {
            return;
        }
        let (Some(path), Some(handle)) = (d.path.clone(), self.handle.clone()) else {
            return;
        };
        d.pdf_indexing = rune::task::spawn_background("pdf text index", move || {
            let runs = pdf_text::extract_text_runs(&path);
            let texts = if runs.is_empty() {
                pdf::extract_text_pages(&path)
            } else {
                runs.iter()
                    .map(|page| {
                        page.iter()
                            .map(|r| r.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .collect()
            };
            handle.update(move |s: &mut State, tx: &mut Tx| {
                if s.doc().is_none_or(|doc| doc.id != id) {
                    tx.live_only();
                }
                if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                    d.pdf_texts = texts;
                    d.pdf_runs = runs;
                    d.pdf_indexed = true;
                    d.pdf_indexing = false;
                }
            });
        })
        .is_ok();
    }

    fn dispatch_pdf(&mut self) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        // Reserve CPU for the first sharp page until it lands. Later requests
        // can use the whole pool once a readable page is already available.
        let full_limit = if self
            .doc()
            .is_some_and(|d| d.kind() == Kind::Pdf && d.pdf_page_renders.is_empty())
        {
            2
        } else {
            pdf::render_workers()
        };
        for (lane, limit) in [(1, full_limit), (0, 2)] {
            let small = lane == 0;
            while self.pdf_workers[lane] < limit {
                let ready = |d: &Doc| {
                    if small {
                        !d.thumb_queue.pending.is_empty()
                    } else {
                        !d.pdf_queue.pending.is_empty()
                    }
                };
                let Some(pos) = self
                    .active
                    .filter(|&i| self.docs.get(i).is_some_and(ready))
                    .or_else(|| small.then(|| self.docs.iter().position(ready)).flatten())
                else {
                    break;
                };
                let d = &mut self.docs[pos];
                let Some(path) = pdf_annot::ui::render_path(d) else { break };
                let id = d.id;
                let render_gen = d.pdf_render_gen;
                let queue = if small {
                    &mut d.thumb_queue
                } else {
                    &mut d.pdf_queue
                };
                let Some((n, r, width)) = queue.take() else {
                    break;
                };
                let key = (n, r);
                let h = handle.clone();
                let renderers = d.pdf_renderers.clone();
                let ratio = pdf_view::page_ratio(d, n, r);
                let spawn = rune::task::spawn("pdf raster", move || {
                    let result = renderers
                        .render(&path, key, width, small, ratio)
                        .map_err(|err| err.to_string());
                    h.update(move |s: &mut State, tx: &mut Tx| {
                        s.pdf_workers[lane] -= 1;
                        let active_id = s.doc().map(|d| d.id);
                        if let Some(d) = s.docs.iter_mut().find(|d| d.id == id) {
                            let queue = if small {
                                &mut d.thumb_queue
                            } else {
                                &mut d.pdf_queue
                            };
                            queue.active.remove(&key);
                            if d.pdf_render_gen != render_gen {
                                tx.live_only();
                                s.dispatch_pdf();
                                return;
                            }
                            match result {
                                Ok(rgba) => {
                                    // Redraw only for pages that can affect the current view.
                                    if active_id != Some(id) || !d.show_pdf_result(key, small) {
                                        tx.live_only();
                                    }
                                    let (px, w, ht) = px_from_rgba(rgba);
                                    if small {
                                        d.thumbs.insert(key, (px, w as f32, ht as f32));
                                    } else if active_id == Some(id)
                                        || d.data.pages.get(d.page) == Some(&key)
                                    {
                                        insert_pdf_page_render(d, key, px, w);
                                    }
                                }
                                Err(err) if !small && d.data.pages.get(d.page) == Some(&key) => {
                                    s.message = format!("Could not render page {n}: {err}");
                                }
                                _ => {}
                            }
                        }
                        s.dispatch_pdf();
                    });
                });
                if let Err(err) = spawn {
                    let queue = if small {
                        &mut d.thumb_queue
                    } else {
                        &mut d.pdf_queue
                    };
                    queue.active.remove(&key);
                    self.message = err.to_string();
                    break;
                }
                self.pdf_workers[lane] += 1;
            }
        }
    }

    fn schedule_pdf_pages(&mut self, id: u64, stage_w: f32) {
        if self.doc().is_some_and(|d| d.id == id && d.pdf_provisional) {
            return;
        }
        let Some(d) = self.docs.iter_mut().find(|d| d.id == id) else {
            return;
        };
        if d.kind() != Kind::Pdf || d.data.pages.is_empty() {
            return;
        }
        d.pdf_last_stage_w = stage_w;
        if d.pdf_scan.is_some() {
            return;
        }
        if d.pdf_mode != PdfViewMode::Read || d.pdf_height == 0. {
            d.schedule_thumbs();
            d.pdf_queue.pending.clear();
            self.dispatch_pdf();
            if self
                .doc()
                .is_some_and(|d| d.id == id && d.pdf_mode == PdfViewMode::Reflow)
            {
                self.index_pdf(id);
            }
            return;
        }
        let len = d.data.pages.len();
        let center = d.page.min(len - 1);
        if center != d.last_center {
            d.backwards = center < d.last_center;
            d.last_center = center;
        }
        d.schedule_thumbs();
        // Fill the whole viewport even at small zoom levels, then read ahead.
        let grid_cols = pdf_view::grid_columns(d);
        if grid_cols >= 4 {
            // 4/8/16-up overview grids are served solely from lightweight grid-sized previews.
            d.pdf_queue.pending.clear();
            self.dispatch_pdf();
            if self.doc().is_some_and(|d| d.id == id) {
                self.index_pdf(id);
                pdf_annot::ui::ensure_loaded(self, id);
            }
            return;
        }
        let offsets = pdf_view::render_order(d, stage_w);
        let mut queue = Vec::new();
        let mut seen = HashSet::new();
        for idx in offsets {
            let key = d.data.pages[idx];
            if !seen.insert(key) {
                continue;
            }
            let (pw, ph) = pdf_view::page_dimensions(d, key.0, key.1, stage_w, d.pdf_height);
            let desired_w = pdf::target_render_width(pw / ph, pw, d.pdf_scale);
            // In 2-up mode, skip full-page sharp renders when the preview already covers the card.
            if grid_cols == 2 && pw.max(ph) * d.pdf_scale.max(1.) <= pdf::PREVIEW_EDGE as f32 {
                continue;
            }
            if d.pdf_page_renders.contains_key(&key) {
                d.pdf_render_lru.retain(|k| *k != key);
                d.pdf_render_lru.push_back(key);
            }
            let needs = d.pdf_stale_pages.contains(&key)
                || match d.pdf_page_renders.get(&key) {
                    Some(&(_, rw)) => rw + 32 < desired_w,
                    None => true,
                };
            if needs {
                queue.push((key.0, key.1, desired_w));
            }
        }
        d.pdf_queue.replace(queue);
        #[cfg(target_os = "linux")]
        if grid_cols == 1 {
            tiles::request(self);
        }
        self.dispatch_pdf();
        if self.doc().is_some_and(|d| d.id == id) {
            self.index_pdf(id);
            pdf_annot::ui::ensure_loaded(self, id);
        }
    }
}
const SUBTITLES: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "sup", "idx", "mks"];
fn choose_subtitle(s: &mut State, tx: &mut Tx) {
    s.player.tracks_open = false;
    let Some(d) = s.doc() else { return };
    let id = d.id;
    let mut options = rune::FileDialogOptions::new().filter("Subtitles", SUBTITLES);
    options.title = "Add subtitle file".into();
    if !d.video.remote() {
        options.directory = d
            .path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|p| p.to_owned());
    }
    tx.open_file(options, move |s: &mut State, result, _| {
        if s.doc().is_none_or(|d| d.id != id) {
            return;
        }
        match result {
            Ok(Some(path)) if SUBTITLES.contains(&engine::extension(&path).as_str()) => {
                s.open_external(&[path])
            }
            Ok(Some(_)) => s.message = "Choose a subtitle file.".into(),
            Err(error) => s.message = error.to_string(),
            _ => {}
        }
    });
}

fn new_note(s: &mut State, tx: &mut Tx) {
    let mut options =
        rune::FileDialogOptions::new().filter("Markdown", &["md", "markdown", "mkd", "mdown"]);
    options.title = "New Markdown note".into();
    options.file_name = Some("Untitled.md".into());
    options.directory = s
        .doc()
        .filter(|d| !d.video.remote())
        .and_then(|d| d.path.as_ref()?.parent().map(|p| p.to_owned()));
    tx.save_file(options, |s: &mut State, result, tx| match result {
        Ok(Some(mut path)) => {
            if !matches!(
                engine::extension(&path).as_str(),
                "md" | "markdown" | "mkd" | "mdown"
            ) {
                path.as_mut_os_string().push(".md");
            }
            match std::fs::File::create_new(&path) {
                Ok(_) => {
                    s.open_external(&[path]);
                    s.reveal(tx);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    s.message = "A file already has that name. Choose another name.".into()
                }
                Err(e) => s.message = format!("Couldn’t create note. {e}"),
            }
        }
        Err(e) => s.message = e.to_string(),
        _ => (),
    });
}

fn choose_files(_: &mut State, tx: &mut Tx) {
    tx.open_files(
        Default::default(),
        |s: &mut State, result, tx| match result {
            Ok(Some(paths)) => {
                s.open_external(&paths);
                s.reveal(tx);
            }
            Err(e) => s.message = e.to_string(),
            _ => (),
        },
    );
}

fn fit_size(w: f32, h: f32, max_w: f32, max_h: f32, zoom: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0);
    }
    let scale = if zoom > 0.0 {
        zoom
    } else {
        (max_w / w).min(max_h / h).min(1.8)
    };
    ((w * scale).max(1.0), (h * scale).max(1.0))
}
fn sample_picker(s: &State, t: &Theme, width: f32, height: f32) -> El {
    let ic = &s.icons;
    let art = s
        .sample_art
        .get_or_init(|| SAMPLES.iter().map(|sample| picture(sample.3)).collect());
    let mut samples = col().gap(2.).child(
        row()
            .w_full()
            .px(8.)
            .h(30.)
            .center_y()
            .child(t.label("Sample files", 17., 600., t.ink))
            .child(el().grow(1.))
            .child(
                t.ghost_icon_label("open-samples", "Open all", &ic.layers, false)
                    .help("Open all samples in tabs")
                    .on_press(|s: &mut State| {
                        s.open_external(
                            &SAMPLES
                                .iter()
                                .filter_map(|f| engine::resolve_sample(f.0).ok())
                                .collect::<Vec<_>>(),
                        )
                    }),
            )
            .child(
                t.icon_btn("samples-close", "Close (Esc)", &ic.x, false)
                    .on_press(|s: &mut State| s.samples_open = false),
            ),
    );
    let thumb = 40.;
    for (i, (_, name, info, _)) in SAMPLES.iter().enumerate() {
        samples = samples.child(
            row()
                .w_full()
                .h(58.)
                .center_y()
                .gap(12.)
                .px(8.)
                .radius(10.)
                .key(*name)
                .role("button")
                .label(*name)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .border(1., Color::TRANSPARENT)
                .hover(t.hover)
                .hover_border(t.line)
                .press(t.field)
                .hover_group()
                .press_scale(0.985)
                .press_motion(ui::ease(0.09), ui::ease(0.16))
                .child(
                    el().size(thumb, thumb)
                        .radius(8.)
                        .clip_rounded(8.)
                        .border(1., if t.light { t.line } else { color("#ffffff16") })
                        .pixels_fit(&art[i], SurfaceFit::Fill),
                )
                .child(
                    col()
                        .gap(2.)
                        .child(t.label(*name, 14., 500., t.ink))
                        .child(t.label(*info, 12., 400., t.soft)),
                )
                .child(el().grow(1.))
                .child(t.icon(&ic.chevron_right, 15., t.soft).group_opacity(0., 1.))
                .on_press(move |s: &mut State| s.open_sample(i)),
        );
    }

    col()
        .key("sample-picker")
        .absolute(0., 0.)
        .size(width, height)
        .center()
        .fill(color(if t.light { "#12131c55" } else { "#00000080" }))
        .transition(rune::Transition::opacity())
        .transition_motion(ui::ease(0.14), ui::ease(0.1))
        .child(
            ui::floating(samples)
                .key("sample-options")
                .modal(true, |s: &mut State| s.samples_open = false)
                .label("Sample files")
                .w(386.)
                .padding(16.)
                .radius(14.)
                .fill(t.stage)
                .border(1., t.edge)
                .shadow(12., 36., color("#00000046")),
        )
}

fn home_view(s: &State, t: &Theme, width: f32, height: f32) -> El {
    let ic = &s.icons;
    let art = s.home_art.get_or_init(|| {
        [
            picture(include_bytes!("../../public/liquid.webp")),
            picture(APP_ICON),
        ]
    });
    let compact = height < 560.;
    let mark = if compact { 76. } else { 96. };
    let modifier = if cfg!(target_os = "macos") {
        "⌘ O"
    } else {
        "Ctrl+O"
    };
    let mut home = col().key("home").size(width, height).center();
    if !t.light {
        let band = (height * 0.38).round();
        home = home.child(
            el().absolute(0., height - band)
                .size(width, band)
                .clip_rounded(0.)
                .child(
                    el().size(width, band * 2.)
                        .absolute(0., -band * 0.09)
                        .pixels_fit(&art[0], SurfaceFit::Stretch),
                )
                .child(el().size(width, band).absolute(0., 0.).linear_gradient(
                    0.,
                    [
                        (0., color("#08090f34")),
                        (0.5, color("#08090fe0")),
                        (1., t.bg),
                    ],
                )),
        );
    }
    let actions = row()
        .center_y()
        .gap(4.)
        .child(
            t.ghost_icon_label("open-stream", "Stream", &ic.link, false)
                .help("Open stream (Ctrl+U)")
                .on_press(cinema::show),
        )
        .child(t.vdivider(12.))
        .child(
            t.ghost_icon_label("new-note", "New note", &ic.file_text, false)
                .help("New Markdown note (Ctrl+N)")
                .on_press(new_note),
        )
        .child(t.vdivider(12.))
        .child(
            t.ghost_icon_label("sample-menu", "Samples", &ic.layers, false)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.samples_open = true;
                    tx.animated();
                }),
        );
    let start = col()
        .items_center()
        .child(el().size(mark, mark).pixels(&art[1]))
        .child(el().h(8.))
        .child(t.label(APP_NAME, if compact { 32. } else { 38. }, 600., t.ink))
        .child(el().h(if compact { 22. } else { 28. }))
        .child(
            t.primary_icon_btn("choose", "Open files", &ic.folder)
                .h(42.)
                .px(18.)
                .gap(10.)
                .radius(9.)
                .child(t.label(modifier, 12., 500., t.action_ink).opacity(0.64))
                .on_press(choose_files),
        )
        .child(el().h(12.))
        .child(t.label("or drop files anywhere", 14., 400., t.soft))
        .child(el().h(if compact { 16. } else { 24. }))
        .child(actions);
    let mut content = row().center_y().child(start);
    if !s.closed.is_empty() {
        content = content
            .gap(((width - 624.) * 0.25).clamp(20., 80.).round())
            .child(t.vdivider(if compact { 198. } else { 240. }))
            .child(tabs::switcher::recent(
                s,
                t,
                (width * 0.41).clamp(278., 398.).round(),
            ));
    }
    home = home
        .child(content)
        .child(el().h(if compact { 22. } else { 40. }));
    home = home.child(
        t.icon_btn("show-keys", "Keyboard shortcuts (?)", &ic.keyboard, false)
            .absolute(width - 48., 14.)
            .on_press(|s: &mut State| s.shortcuts = true),
    );
    if cfg!(feature = "dev") {
        let version_label = format!("dev · v{}", updater::CURRENT_VERSION);
        let style = rune::TextStyle::new(11.5, 500.)
            .family(rune::Family::Named("IBM Plex Mono"));
        let (label_w, _) = rune::text::measure(&version_label, &[], style, None);
        let badge_w = (label_w.ceil() + 16.).max(48.);
        home = home.child(
            row()
                .key("dev-badge-home")
                .h(26.)
                .w(badge_w)
                .px(8.)
                .center()
                .radius(6.)
                .absolute((width - badge_w - 12.).max(12.), height - 38.)
                .child(t.mono(version_label, 11.5, 500., color("#34d399"))),
        );
    } else if !s.updater.banner_visible() {
        let version_label = format!("v{}", updater::CURRENT_VERSION);
        let style = rune::TextStyle::new(11.5, 400.)
            .family(rune::Family::Named("IBM Plex Mono"));
        let (label_w, _) = rune::text::measure(&version_label, &[], style, None);
        let badge_w = (label_w.ceil() + 16.).max(48.);
        home = home.child(
            row()
                .key("check-updates-home")
                .role("button")
                .label(format!("{APP_NAME} {version_label} — Check for updates"))
                .help("Check for updates")
                .help_delay(0.45)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(26.)
                .w(badge_w)
                .px(8.)
                .center()
                .radius(6.)
                .hover(t.hover)
                .absolute((width - badge_w - 12.).max(12.), height - 38.)
                .child(t.mono(version_label, 11.5, 400., t.soft))
                .on_press(|s: &mut State| updater::start_check(s, true)),
        );
    }
    if s.samples_open {
        home = home.child(sample_picker(s, t, width, height));
    }
    home
}

// Avoid flashing a filename for a single frame between selecting a tab and
// displaying its contents. Slow loads still get feedback, with one timed wake.
const OPENING: rune::WakeKey = rune::WakeKey::new(2);
fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.opening_at.is_some_and(|t| t <= now) {
        s.opening_at = None;
        if s.doc().is_some_and(|d| d.loading && d.error.is_none()) {
            s.opening_label = s.doc().map(|d| d.id);
            tx.animated();
            return true;
        }
    }
    let saved_elapsed = s.save_confirmation.is_some_and(|(_, until)| now >= until);
    if saved_elapsed {
        s.save_confirmation = None;
        tx.animated();
    }
    let notice_changed = feedback::poll(s, now, tx);
    let update_changed = updater::poll(s, now, tx);
    let annot_changed = pdf_annot::ui::poll(s, now, tx);
    let pdf_changed = pdf_view::poll(s, now, tx);
    viewer::poll(s, now, tx)
        || saved_elapsed
        || notice_changed
        || update_changed
        || annot_changed
        || pdf_changed
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (w, h) = cx.window_size();
    s.window_w.set(w);
    let full = cx.is_full_screen();
    s.fullscreen.set(full);
    let t = Theme::new(s.light, w);
    cx.focus_ring(2., 1., t.accent);
    let mut root = col()
        .size(w, h)
        .fill(t.bg)
        .hover_motion_within(ui::ease(0.11), ui::ease(0.16));
    let mut height = h;
    if !full {
        root = root.child(tabs::bar(s, &t, w));
        height -= tabs::HEIGHT;
    }
    s.stage_height.set(height);
    let content = if let Some(d) = s.doc() {
        if let Some(err) = &d.error {
            col()
                .size(w, height)
                .center()
                .gap(16.)
                .child(t.icon(&s.icons.file_text, 28., t.soft))
                .child(
                    col()
                        .gap(6.)
                        .items_center()
                        .child(
                            t.label(
                                format!("Couldn’t open {}", d.source_name()),
                                18.,
                                550.,
                                t.ink,
                            )
                            .max_w(w - 96.)
                            .truncate_middle(),
                        )
                        .child(
                            t.label(err, 14., 400., t.muted)
                                .max_w((w - 100.).min(520.))
                                .wrap(),
                        ),
                )
                .child(
                    t.secondary_icon_btn("open-another", "Open another file", &s.icons.folder)
                        .on_press(choose_files),
                )
        } else if d.loading && d.kind() == Kind::Audio && d.song.is_some() {
            viewer::stage(s, d, w, height, full, cx.env().scale)
        } else if d.loading && d.kind() == Kind::Video {
            // Match the video surface until mpv supplies the first frame.
            let canvas = el().size(w, height).fill(color("#000000"));
            if d.video.remote() {
                canvas.center().child(
                    col()
                        .items_center()
                        .gap(14.)
                        .child(t.label(
                            d.video.status(),
                            16.,
                            500.,
                            color("#fffaf2"),
                        ))
                        .child(
                            t.secondary_icon_btn("stream-cancel", "Cancel", &s.icons.x)
                                .on_press(|s: &mut State| {
                                    if let Some(i) = s.active {
                                        s.close_tab(i)
                                    }
                                }),
                        ),
                )
            } else if let Some((px, ..)) = &d.preview {
                canvas.child(el().size(w, height).pixels_fit(px, SurfaceFit::Fit))
            } else {
                canvas
            }
        } else if d.loading {
            let mut stage = col()
                .key(format!("opening-{}", d.id))
                .size(w, height)
                .center()
                .on_mount(|s: &mut State, tx| {
                    let when = tx.clock() + 0.55;
                    s.opening_at = Some(when);
                    tx.wake_at_key(OPENING, when);
                    tx.live_only();
                });
            if s.opening_label == Some(d.id) {
                stage = stage.child(t.label("Opening…", 14., 400., t.soft));
            }
            stage
        } else {
            match d.kind() {
                Kind::Image | Kind::Video | Kind::Audio => {
                    viewer::stage(s, d, w, height, full, cx.env().scale)
                }
                Kind::Pdf => pdf_view::reader(s, d, &t, w, height, full),
                Kind::Text => text_view::reader(s, d, &t, w, height),
                Kind::Archive => archive_view::reader(s, d, &t, w, height),
            }
        }
    } else {
        home_view(s, &t, w, height)
    };
    root = root.child(content).child(tabs::window_title(s));
    let bottom = h - if s
        .doc()
        .is_some_and(|d| d.kind() == Kind::Video && d.error.is_none())
    {
        132.
    } else if s
        .doc()
        .is_some_and(|d| d.kind() == Kind::Archive && d.error.is_none())
    {
        42.
    } else {
        16.
    };
    let update = updater::view(s, &t, w, bottom);
    let update_h = updater::banner_height(s);
    let notice_bottom = if update_h > 0. {
        bottom - update_h - 8.
    } else if s.doc().is_none() {
        // Keep home-page notices clear of the bottom-right version badge.
        bottom - 34.
    } else {
        bottom
    };
    if !s.message.is_empty() {
        let max_w = (w - 32.).max(120.);
        let msg_w = ui::measure_text(&s.message, ui::sans(13., 500.)).ceil();
        let card_w = (12. + msg_w + 8. + 26. + 6. + 2.).min(max_w);
        root = root.child(
            row()
                .key("notice")
                .absolute((w - card_w - 16.).max(16.), notice_bottom - 38.)
                .size(card_w, 38.)
                .pl(12.)
                .pr(6.)
                .center_y()
                .gap(8.)
                .radius(10.)
                .clip_rounded(10.)
                .fill(t.stage)
                .border(1., t.edge)
                .shadow(6., 20., t.paper_shadow)
                .origin(1., 1.)
                .transition(rune::Transition::opacity())
                .transition_motion(ui::ease(0.14), ui::ease(0.12))
                .animated_changes()
                .frame_motion(ui::ease(0.18))
                .child(
                    t.label(&s.message, 13., 500., t.ink)
                        .max_w((max_w - 54.).max(60.))
                        .truncate_middle()
                        .grow(1.),
                )
                .child(
                    t.icon_btn("dismiss", "Dismiss", &s.icons.x, false)
                        .size(26., 26.)
                        .on_press(|s: &mut State| s.message.clear()),
                ),
        );
    }
    if let Some(notice) = feedback::view(s, &t, w, notice_bottom) {
        root = root.child(notice);
    }
    if let Some(update) = update {
        root = root.child(update);
    }
    if let Some(menu) = tabs::menu::overlay(s, &t, w, h) {
        root = root.child(menu);
    }
    if s.shortcuts {
        root = root.child(viewer::shortcuts(s, &t, w, h));
    }
    if s.switcher.is_some() {
        root = root.child(tabs::switcher::dialog(s, &t, w, h));
    }
    if s.stream_form.is_some() {
        root = root.child(cinema::dialog(s, &t, w, h));
    }
    if s.archive_create.is_some() {
        root = root.child(archive_view::create_dialog(s, &t, w, h));
    }
    if s.drop_hover {
        root = root.child(
            el().key("file-drop-target")
                .absolute(4., 4.)
                .size(w - 8., h - 8.)
                .transition(rune::Transition::opacity())
                .transition_motion(ui::ease(0.1), ui::ease(0.08))
                .fill(t.accent_bg)
                .border(2., t.accent)
                .radius(10.),
        );
    }
    if let Some(dialog) = print::dialog(s, &t, w, h) {
        root = root.child(dialog);
    }
    if let Some(dialog) = close_guard::dialog(s, &t, w, h) {
        root = root.child(dialog);
    }
    root.on_drop_hover_within(|s: &mut State, over, _| s.drop_hover = over)
        .on_drop_files(|s: &mut State, files, tx| {
            s.drop_hover = false;
            s.switcher = None;
            s.open_external(files);
            s.reveal(tx);
        })
}

fn key(s: &mut State, key: &Key, mods: rune::Mods, tx: &mut Tx) -> bool {
    if s.pending_close.is_some() {
        return close_guard::key(s, key, tx);
    }
    if s.print_dialog.is_some() {
        return print::key(s, key, mods, tx);
    }
    if s.archive_create.is_some() {
        return archive_view::create_dialog_key(s, key, tx);
    }
    if s.doc()
        .and_then(|d| d.archive.as_ref())
        .is_some_and(|ar| ar.has_blocking_overlay())
    {
        return archive_view::key(s, key, mods, tx);
    }
    if s.tab_menu.is_some() {
        return tabs::menu::on_key(s, key, mods, tx);
    }
    if s.stream_form.is_some() {
        if matches!(key, Key::Enter) {
            cinema::submit(s, tx);
            return true;
        }
        if matches!(key, Key::Escape) {
            s.stream_form = None;
            return true;
        }
        return false;
    }
    if s.player.episodes_open && matches!(key, Key::Escape) {
        s.player.episodes_open = false;
        return true;
    }
    if s.shortcuts {
        if matches!(key, Key::Escape | Key::Function(1) | Key::Command('/'))
            || matches!(key,Key::Text(c) if c=="?")
        {
            s.shortcuts = false;
            tx.animated();
            return true;
        }
        return false;
    }
    if s.player.tracks_open && matches!(key, Key::Escape) {
        s.player.tracks_open = false;
        return true;
    }
    if s.samples_open {
        if matches!(key, Key::Escape) {
            s.samples_open = false;
            return true;
        }
        return false;
    }
    if s.switcher.is_some() {
        if matches!(key, Key::Escape | Key::Command('k')) {
            tabs::switcher::dismiss(s, tx);
            return true;
        }
        return false;
    }
    if matches!(key, Key::Command('k')) {
        s.player.tracks_open = false;
        s.player.episodes_open = false;
        tabs::switcher::show(s, tx);
        return true;
    }
    if mods.shift && matches!(key, Key::Command('t')) && !s.closed.is_empty() {
        s.reopen_tab();
        s.reveal(tx);
        return true;
    }
    if s.tab_key(key, mods, tx) {
        return true;
    }
    match key {
        Key::Command('q') => tx.request_quit(),
        Key::Command('n')
            if mods.shift && s.doc().is_some_and(|d| d.kind() == Kind::Archive && !d.loading) =>
        {
            archive_view::open_new_folder(s, tx)
        }
        Key::Command('n') => new_note(s, tx),
        Key::Command('p')
            if mods.shift
                && s.doc().is_some_and(|d| {
                    d.text_meta
                        .as_ref()
                        .is_some_and(|m| m.format == writing::TextFormat::Markdown)
                }) =>
        {
            text_view::toggle_preview_mode(s, tx)
        }
        Key::Command('p') if !mods.shift => print::open(s, tx),
        Key::Command('u')
            if mods.shift
                || !s.doc().is_some_and(|d| {
                    d.kind() == Kind::Text
                        && !d.loading
                        && d.large_doc.is_none()
                        && d.text_meta.as_ref().is_some_and(|m| {
                            m.format.supports_underline() && m.history_preview.is_none()
                        })
                }) =>
        {
            cinema::show(s, tx)
        }
        Key::Command('o') => choose_files(s, tx),
        Key::Command(c @ ('+' | '=' | '-' | '0'))
            if s.doc().is_some_and(|d| d.kind() == Kind::Text && !d.loading) =>
        {
            text_view::zoom(s, *c, tx)
        }
        Key::Command('g')
            if !mods.shift && s.doc().is_some_and(|d| d.kind() == Kind::Text && !d.loading) =>
        {
            text_view::open_goto(s, tx)
        }
        Key::Command('s')
            if s.doc()
                .is_some_and(|d| d.kind() == Kind::Text && !d.loading && d.large_doc.is_none()) =>
        {
            text_view::save(s, mods.shift, tx)
        }
        Key::Command('h')
            if mods.shift
                && s.doc().is_some_and(|d| {
                    d.kind() == Kind::Text && !d.loading && d.large_doc.is_none()
                }) =>
        {
            text_view::toggle_history(s, tx)
        }
        Key::Command('e') if mods.shift && s.doc().is_some_and(|d| d.explorer.is_some()) => {
            explorer::toggle(s, s.window_w.get(), tx)
        }
        Key::Command('f') | Key::Function(3)
            if s.doc()
                .is_some_and(|d| matches!(d.kind(), Kind::Text | Kind::Pdf | Kind::Archive) && !d.loading) =>
        {
            if matches!(key, Key::Function(3)) && s.doc().is_some_and(|d| d.kind() != Kind::Archive) {
                repeat_find(s, if mods.shift { -1 } else { 1 }, tx);
            } else {
                open_find(s, tx);
            }
        }
        Key::Escape if s.doc().is_some_and(|d| d.pdf_jump_edit || d.find_open) => {
            if s.doc().is_some_and(|d| d.pdf_jump_edit) {
                s.doc_mut().unwrap().pdf_jump_edit = false;
            } else if s.doc().is_some_and(|d| d.kind() == Kind::Text) {
                text_view::close_search(s, tx);
            } else if s.doc().is_some_and(|d| d.kind() == Kind::Archive) {
                archive_view::close_search(s, tx);
            } else {
                s.doc_mut().unwrap().find_open = false;
            }
        }
        Key::Escape
            if s.doc()
                .is_some_and(|d| d.goto_input.is_some()) =>
        {
            text_view::close_goto(s, tx);
        }
        Key::Escape
            if s.doc()
                .is_some_and(|d| d.text_meta.as_ref().is_some_and(|m| m.history_open)) =>
        {
            text_view::close_history(s, tx);
        }
        Key::Escape
            if s.doc().is_some_and(|d| d.kind() == Kind::Pdf && d.pdf_mode == PdfViewMode::Read)
                && pdf_view::grid_escape(s, tx) => {}
        Key::Escape
            if s.doc().and_then(|d| d.pdf_annots.as_ref()).is_some_and(|a| {
                a.pending_selection.is_some()
                    || a.selected.is_some()
                    || (!s.fullscreen.get()
                        && (a.tool != pdf_annot::AnnotTool::Select || a.toolbar_open))
            }) =>
        {
            pdf_annot::ui::key(s, key, mods, tx);
        }
        Key::Escape
            if s.doc().is_some_and(|d| {
                d.archive.as_ref().is_some_and(|ar| ar.address_editing)
            }) =>
        {
            archive_view::close_address(s, tx);
        }
        Key::Escape => tx.set_full_screen(false),
        Key::Function(11) => s.toggle_focus(tx),
        Key::Command('/') | Key::Function(1) => s.shortcuts = true,
        Key::Text(c)
            if mods.alt
                && !mods.ctrl
                && !mods.cmd
                && c.eq_ignore_ascii_case("d")
                && s.doc().is_some_and(|d| d.kind() == Kind::Archive && !d.loading) =>
        {
            archive_view::open_address(s, tx);
        }
        Key::Up | Key::Down | Key::Home | Key::End
            if s.doc().is_some_and(|d| d.kind() == Kind::Archive && d.find_open) =>
        {
            archive_view::key(s, key, mods, tx);
        }
        _ if s.doc().is_some_and(|d| {
            d.pdf_jump_edit
                || d.find_open
                || d.goto_input.is_some()
                || d.archive.as_ref().is_some_and(|ar| ar.address_editing)
        }) =>
        {
            return false;
        }
        Key::Text(c) if c == "?" && !s.doc().is_some_and(|d| d.body.is_some()) => {
            s.shortcuts = true
        }
        Key::Command('l') => s.light = !s.light,
        _ if pdf_view::grid_key(s, key, mods, tx) => {}
        _ if s.doc().is_some_and(|d| {
            d.kind() == Kind::Pdf
                && d.pdf_mode == PdfViewMode::Read
                && pdf_view::grid_columns(d) < 2
        }) && pdf_annot::ui::key(s, key, mods, tx) => {}
        _ if pdf_view::key(s, key, mods, tx) => {}
        _ if archive_view::key(s, key, mods, tx) => {}
        _ => return s.viewer_key(key, tx),
    }
    true
}
fn open_find(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut() {
        if !d.find_open && d.kind() == Kind::Text {
            text_view::find_selection(d);
        }
        focus_find(d, tx);
    }
}

fn repeat_find(s: &mut State, delta: isize, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    if d.find_input.text.trim().is_empty() {
        open_find(s, tx);
        return;
    }
    focus_find(d, tx);
    if d.kind() == Kind::Pdf {
        pdf_view::next_match(s, delta, tx);
    } else if d.large_doc.is_some() {
        large_text::jump_match(s, delta, tx);
    } else {
        text_view::jump_match(s, delta, tx);
    }
}

fn focus_find(d: &mut Doc, tx: &mut Tx) {
    d.goto_input = None;
    d.pdf_jump_edit = false;
    d.find_open = true;
    let input = if d.kind() == Kind::Pdf {
        "pdf-find-input"
    } else {
        "find-input"
    };
    tx.focus(input, false);
    d.find_input.set_selection(0, d.find_input.text.len());
}

fn launch_files(
    mut args: impl Iterator<Item = std::ffi::OsString>,
    cwd: &std::path::Path,
) -> (Vec<PathBuf>, bool) {
    let mut paths = vec![];
    let mut light = false;
    while let Some(arg) = args.next() {
        if matches!(
            arg.to_str(),
            Some(
                "--snap"
                    | "--script"
                    | "--tree"
                    | "--size"
                    | "--scale"
                    | "--frames"
                    | "--html"
                    | "--strip"
            )
        ) {
            args.next();
            continue;
        }
        if arg == "--files" || arg == "--" {
            paths.extend(args.map(PathBuf::from));
            break;
        }
        if arg == "--light" {
            light = true;
        } else if arg == "--open" {
            if let Some(value) = args.next() {
                if let Some(i) = value
                    .to_str()
                    .and_then(|v| v.strip_prefix("sample:"))
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    if let Some(f) = SAMPLES.get(i.saturating_sub(1)) {
                        if let Ok(path) = engine::resolve_sample(f.0) {
                            paths.push(path);
                        }
                    }
                } else {
                    paths.push(value.into());
                }
            }
        } else if !arg.to_string_lossy().starts_with('-')
            && (cinema::network(std::path::Path::new(&arg)) || cwd.join(&arg).is_file())
        {
            paths.push(arg.into());
        }
    }
    let paths: Vec<_> = paths
        .iter()
        .filter_map(|p| {
            if let Some(uri) = p.to_str().filter(|s| s.starts_with("file://")) {
                url::Url::parse(uri).ok()?.to_file_path().ok()
            } else if cinema::network(p) {
                Some(p.clone())
            } else {
                std::path::absolute(cwd.join(p)).ok()
            }
        })
        .collect();

    (paths, light)
}
const APP_NAME: &str = if cfg!(feature = "dev") {
    "FileSmith Dev"
} else {
    "FileSmith"
};
const APP_ID: &str = if cfg!(feature = "dev") {
    "dev.filesmith.FilesmithDev"
} else {
    "dev.filesmith.Filesmith"
};
const APP_ICON: &[u8] = if cfg!(feature = "dev") {
    include_bytes!("../art/app-icon-dev.png")
} else {
    include_bytes!("../art/app-icon.png")
};

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--version" || a == "-V")
    {
        if cfg!(feature = "dev") {
            println!("filesmith-dev {}", updater::CURRENT_VERSION);
        } else {
            println!("filesmith {}", updater::CURRENT_VERSION);
        }
        return;
    }
    #[cfg(target_os = "linux")]
    {
        let arg = std::env::args_os().nth(1);
        let prepare = arg.as_deref() == Some(std::ffi::OsStr::new("--prepare-runtime"));
        if let Err(err) = runtime::init() {
            eprintln!("Failed to prepare FileSmith runtime: {err}");
            if prepare {
                std::process::exit(1);
            }
        }
        if prepare {
            return;
        }
        if arg.is_some_and(|a| a == "--check-runtime") {
            if let Err(err) = runtime::check() {
                eprintln!("Runtime check failed: {err}");
                std::process::exit(1);
            }
            return;
        }
    }
    #[cfg(windows)]
    updater::cleanup_old_binary();
    rune::set_app_id(APP_ID);
    if !rune::is_headless() && !rune::single_instance(APP_ID) {
        return;
    }
    let (paths, light) = launch_files(
        std::env::args_os().skip(1),
        &std::env::current_dir().unwrap_or_default(),
    );
    let app = App::new(AppSpec {
        poll: Some(poll),
        min_size: Some((680., 460.)),
        on_key: Some(|s: &mut State, event, tx| key(s, &event.key, event.mods, tx)),
        ..AppSpec::new(APP_NAME, INITIAL_WINDOW, State::new, view)
    })
    .wheel_curve(rune::WheelCurve::FastStart);
    let handle = app.handle();
    // Queue the foreground document before icon, font, and event-loop setup.
    let mut s = State {
        handle: Some(handle.clone()),
        starting: !rune::is_headless(),
        light,
        ..State::empty()
    };
    session::restore(&mut s);
    s.light |= light;
    let restored = s.active;
    s.open_external(&paths);
    if s.active == restored
        && s.doc().is_some_and(|d| d.loading && !d.requested)
        && s.playback.is_none()
    {
        s.activate();
    }
    let _ = rune::set_app_icon(APP_ICON.to_vec());
    for bytes in [
        include_bytes!("../fonts/sans.ttf").as_slice(),
        include_bytes!("../fonts/mono.ttf").as_slice(),
        include_bytes!("../fonts/mono-medium.ttf").as_slice(),
    ] {
        let _ = rune::text::add_font(bytes);
    }
    s.icons = Icons::load();
    app.init(move || s)
        .on_ready(move |_| {
            handle.update(|s: &mut State, tx| {
                if s.starting {
                    s.starting = false;
                    #[cfg(all(target_os = "linux", not(feature = "dev")))]
                    let _ = std::thread::Builder::new()
                        .name("update cleanup".into())
                        .spawn(updater::cleanup);
                    #[cfg(not(feature = "dev"))]
                    updater::schedule_startup(s, tx);
                    if let Some(d) = s
                        .doc()
                        .filter(|d| matches!(d.kind(), Kind::Audio | Kind::Video))
                    {
                        mpv::start(s, !d.resume_paused);
                    }
                }
                tx.live_only();
            })
        })
        .settle_ready(std::time::Duration::from_secs(20), |s| {
            s.doc().is_none_or(|d| {
                d.error.is_some()
                    || (!d.loading
                        && !d.video.loading_list
                        && (d.kind() != Kind::Audio
                            || (!s.reading_song
                                && !d.folder.as_ref().is_some_and(|f| f.scanning)
                                && (!s.player.waveform || d.wave_done)))
                        && (d.kind() != Kind::Pdf
                            || (!d.pdf_provisional
                                && !d.pdf_indexing
                                && d.pdf_queue.pending.is_empty()
                                && d.pdf_queue.active.is_empty()
                                && d.thumb_queue.pending.is_empty()
                                && d.thumb_queue.active.is_empty())))
            })
        })
        .on_close_request(|s, _| {
            if close_guard::defer(s, close_guard::Request::Exit) {
                rune::CloseResponse::Defer
            } else {
                rune::CloseResponse::Close
            }
        })
        .on_quit_request(|s, _| {
            if close_guard::defer(s, close_guard::Request::Exit) {
                rune::QuitResponse::Defer
            } else {
                rune::QuitResponse::Quit
            }
        })
        .on_close(session::shutdown)
        .on_quit(session::shutdown)
        .on_open_args(|s, launch, tx| {
            let (paths, _) = launch_files(launch.args.into_iter(), &launch.cwd.unwrap_or_default());
            s.handle_launch(&paths, tx);
        })
        .on_open_files(State::handle_launch)
        .run();
}
#[cfg(test)]
mod native_render_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn launcher_preserves_stream_urls_and_decodes_file_uris() {
        let (files, _) = launch_files(
            [
                "--files",
                "file:///tmp/a%20%231.mkv",
                "https://media.test/episode.m3u8?abc=1&x=2",
                "magnet:?xt=urn:btih:0123456789012345678901234567890123456789",
            ]
            .into_iter()
            .map(std::ffi::OsString::from),
            std::path::Path::new("/tmp"),
        );
        assert_eq!(files[0], PathBuf::from("/tmp/a #1.mkv"));
        assert_eq!(
            files[1],
            PathBuf::from("https://media.test/episode.m3u8?abc=1&x=2")
        );
        assert!(cinema::network(&files[2]));
    }
    #[test]
    fn explicit_video_open_overrides_a_tab_pause_and_preserves_position() {
        let mut s = State::new();
        let video = engine::resolve_sample("ridge-clip.mp4").unwrap();
        let pdf = engine::resolve_sample("scan-pack.pdf").unwrap();
        s.open_external(&[video.clone(), pdf]);
        let d = s.doc_mut().unwrap();
        d.loading = false;
        d.time = 1.5;
        d.data.info.duration = 6.;
        s.select_tab(1);
        assert!(s.docs[0].resume_paused);
        s.open_external(std::slice::from_ref(&video));
        assert!(!s.docs[0].resume_paused);
        assert_eq!(s.docs[0].time, 1.5);
        s.docs[0].time = 6.;
        s.select_tab(1);
        s.open_external(&[video]);
        assert_eq!(s.docs[0].time, 0.);
        assert_eq!(s.active, Some(0));
        assert_eq!(s.docs.len(), 2);
    }

    #[test]
    fn latest_viewport_supersedes_zoom_and_skips_inflight_pages() {
        let mut q = PdfQueue::default();
        q.replace(vec![(1, 0, 800), (2, 0, 800)]);
        assert_eq!(q.take(), Some((1, 0, 800)));
        q.replace(vec![(1, 0, 1600), (2, 0, 1600)]);
        assert_eq!(q.take(), Some((2, 0, 1600)));
        assert_eq!(q.take(), None);
        q.replace(vec![(95, 0, 800), (2, 0, 800)]);
        q.active.remove(&(1, 0));
        assert_eq!(q.take(), Some((95, 0, 800)));
        assert_eq!(q.take(), None);
    }

    #[test]
    fn grid_prefetch_is_bounded_and_preserves_visible_priority() {
        let mut d = State::make_doc(1, None, "book".into(), Kind::Pdf);
        d.data.pages = (1..=5000).map(|n| (n, 0)).collect();
        d.pdf_last_stage_w = 1800.;
        d.pdf_height = 796.;
        d.pdf_fit_mode = PdfFitMode::Grid(4);
        d.pdf_scroll[1] = 20_000.;
        let mounted = pdf_view::render_order(&d, d.pdf_last_stage_w);
        d.schedule_thumbs();
        let pending = &d.thumb_queue.pending;
        assert_eq!(pending.front().unwrap().0, mounted[0] as u32 + 1);
        let last = *mounted.iter().max().unwrap() as u32 + 1;
        assert!(pending.iter().any(|job| job.0 == last + 12));
        assert!(pending.len() <= mounted.len() + 33);
        assert!(d.pdf_queue.pending.is_empty());
    }

    #[test]
    fn enlarging_grid_cards_upgrades_previews_without_blanking_them() {
        let mut d = State::make_doc(1, None, "book".into(), Kind::Pdf);
        d.data.pages = (1..=32).map(|n| (n, 0)).collect();
        d.pdf_last_stage_w = 1800.;
        d.pdf_height = 800.;
        d.pdf_fit_mode = PdfFitMode::Grid(16);
        d.thumbs.insert((1, 0), (Pixels::new(), 99., 128.));
        d.schedule_thumbs();
        assert!(!d.thumb_queue.pending.iter().any(|job| job.0 == 1));

        d.pdf_fit_mode = PdfFitMode::Grid(4);
        d.schedule_thumbs();
        assert_eq!(d.thumb_queue.take(), Some((1, 0, pdf::PREVIEW_EDGE)));
        assert!(d.thumbs.contains_key(&(1, 0)));
        d.schedule_thumbs();
        assert!(!d.thumb_queue.pending.iter().any(|job| job.0 == 1));
    }

    #[test]
    fn thumbnail_window_follows_long_documents_and_rotation() {
        let mut d = State::make_doc(1, None, "book".into(), Kind::Pdf);
        d.data.pages = (1..=5000).map(|n| (n, 0)).collect();
        d.data.pages[3500].1 = 1;
        d.page = 3500;
        d.pdf_sidebar_open = true;
        d.sidebar_start = 4450;
        d.schedule_thumbs();
        assert_eq!(d.thumb_queue.take(), Some((3501, 1, pdf::PREVIEW_EDGE)));
        assert!(d.thumb_queue.pending.iter().any(|j| j.0 == 4451));
        assert!(d.thumb_queue.pending.len() < 32);
    }
}
