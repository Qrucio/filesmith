//! Native ZIP archive viewer & manager following FileSmith's design language.
use super::*;
use crate::archive::{self, ArchiveEntry, ArchiveIndex, PreviewData};
use crate::syntax;
use rune::Span;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const TOOLBAR_H: f32 = 44.;
const HEADER_H: f32 = 28.;
const ROW_H: f32 = 30.;
const STATUS_H: f32 = 28.;
const INSPECTOR_W: f32 = 304.;
const INSPECTOR_BREAKPOINT: f32 = 860.;
const COMPACT_BREAKPOINT: f32 = 720.;
const MEDIUM_BREAKPOINT: f32 = 980.;
const MAX_PREVIEW_CACHE: usize = 24;
const MAX_PREVIEW_LINES: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SortCol {
    Name,
    Size,
    Packed,
    Ratio,
    Modified,
}

#[derive(Clone, Debug)]
enum CachedPreview {
    Image {
        px: Pixels,
        width: u32,
        height: u32,
    },
    Svg {
        px: Option<(Pixels, u32, u32)>,
        dims: Option<String>,
        excerpt: String,
        spans_dark: Vec<Span>,
        spans_light: Vec<Span>,
        truncated: bool,
        render_error: Option<String>,
    },
    Text {
        excerpt: String,
        spans_dark: Vec<Span>,
        spans_light: Vec<Span>,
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

#[derive(Clone, Debug)]
pub(crate) struct ArchiveTask {
    pub label: String,
    pub detail: String,
    pub done: usize,
    pub total: usize,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
enum VerifyStatus {
    Ok(usize, usize),
    Failed(usize, String),
}

#[derive(Clone, Debug)]
pub(crate) enum ContextTarget {
    Entry(usize),
    Background,
    AddressBar,
}

#[derive(Clone, Debug)]
pub(crate) struct RenameDialog {
    pub old_path: String,
    pub old_name: String,
    pub is_dir: bool,
    pub input: TextEdit,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct NewFolderDialog {
    pub parent_dir: String,
    pub input: TextEdit,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct CommentDialog {
    pub input: TextEdit,
    pub error: Option<String>,
}

fn format_exact_bytes(bytes: u64) -> String {
    let s = bytes.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + 6);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.push_str(if bytes == 1 { " byte" } else { " bytes" });
    out
}

pub(crate) struct ArchiveState {
    pub index: Arc<ArchiveIndex>,
    index_gen: u64,
    nav_gen: u64,
    pub current_dir: String,
    nav_back: Vec<String>,
    nav_forward: Vec<String>,
    pub sort_col: SortCol,
    pub sort_asc: bool,
    pub flat_mode: bool,
    pub selected: HashSet<usize>,
    pub anchor: Option<usize>,
    pub visible_rows: Vec<usize>,
    last_query: String,
    preview_entry: Option<usize>,
    preview_cache: HashMap<usize, CachedPreview>,
    preview_lru: VecDeque<usize>,
    preview_pending: HashSet<usize>,
    pub preview_open: Option<bool>,
    temp_dir: Option<Arc<tempfile::TempDir>>,
    pub confirm_delete: Option<Vec<String>>,
    pub context_menu: Option<(ContextTarget, f32, f32)>,
    pub rename_dialog: Option<RenameDialog>,
    pub new_folder_dialog: Option<NewFolderDialog>,
    pub comment_dialog: Option<CommentDialog>,
    pub address_editing: bool,
    pub address_input: TextEdit,
    pub svg_show_code: bool,
    pub svg_backdrop: crate::svg_preview::SvgBackdrop,
    pub svg_preview_entry: Option<usize>,
    pub svg_zoom: f32,
    pub svg_pan: [f32; 2],
    pub task: Option<ArchiveTask>,
    verify_status: Option<VerifyStatus>,
}

impl ArchiveState {
    pub(crate) fn new(index: ArchiveIndex) -> Self {
        let mut st = Self {
            index: Arc::new(index),
            index_gen: 1,
            nav_gen: 1,
            current_dir: String::new(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            sort_col: SortCol::Name,
            sort_asc: true,
            flat_mode: false,
            selected: HashSet::new(),
            anchor: None,
            visible_rows: Vec::new(),
            last_query: String::new(),
            preview_entry: None,
            preview_cache: HashMap::new(),
            preview_lru: VecDeque::new(),
            preview_pending: HashSet::new(),
            preview_open: None,
            temp_dir: None,
            confirm_delete: None,
            context_menu: None,
            rename_dialog: None,
            new_folder_dialog: None,
            comment_dialog: None,
            address_editing: false,
            address_input: TextEdit::new(""),
            svg_show_code: false,
            svg_backdrop: crate::svg_preview::SvgBackdrop::Checker,
            svg_preview_entry: None,
            svg_zoom: 1.0,
            svg_pan: [0., 0.],
            task: None,
            verify_status: None,
        };
        st.rebuild_rows("");
        st
    }

    pub(crate) fn replace_index(&mut self, index: ArchiveIndex, query: &str) {
        self.index = Arc::new(index);
        self.index_gen = self.index_gen.wrapping_add(1);
        self.preview_cache.clear();
        self.preview_lru.clear();
        self.preview_pending.clear();
        self.preview_entry = None;
        self.temp_dir = None;
        self.selected.clear();
        self.anchor = None;
        self.confirm_delete = None;
        self.context_menu = None;
        self.verify_status = None;
        if !self.current_dir.is_empty() && !self.index.dir_stats.contains_key(&self.current_dir) {
            self.current_dir.clear();
        }
        self.rebuild_rows(query);
    }

    fn cache_preview(&mut self, entry_idx: usize, value: CachedPreview) {
        if self.preview_cache.contains_key(&entry_idx) {
            self.preview_lru.retain(|&i| i != entry_idx);
        } else if self.preview_cache.len() >= MAX_PREVIEW_CACHE
            && let Some(oldest) = self.preview_lru.pop_front()
        {
            self.preview_cache.remove(&oldest);
        }
        self.preview_cache.insert(entry_idx, value);
        self.preview_lru.push_back(entry_idx);
    }

    pub(crate) fn has_blocking_overlay(&self) -> bool {
        self.confirm_delete.is_some()
            || self.context_menu.is_some()
            || self.rename_dialog.is_some()
            || self.new_folder_dialog.is_some()
            || self.comment_dialog.is_some()
    }

    fn inspector_visible(&self, w: f32) -> bool {
        self.preview_open.unwrap_or(w >= INSPECTOR_BREAKPOINT)
    }

    fn rebuild_rows(&mut self, raw_query: &str) {
        let query = raw_query.trim().to_ascii_lowercase();
        let query_changed = self.last_query != query;
        self.last_query = query.clone();
        if query_changed {
            self.nav_gen = self.nav_gen.wrapping_add(1);
        }
        let mut rows: Vec<usize> = if !query.is_empty() {
            (0..self.index.entries.len())
                .filter(|&i| self.index.matches_query(i, raw_query))
                .collect()
        } else if self.flat_mode {
            self.index
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.is_dir)
                .map(|(i, _)| i)
                .collect()
        } else {
            self.index.dir_children(&self.current_dir).to_vec()
        };

        let index = &self.index;
        let sort_col = self.sort_col;
        let sort_asc = self.sort_asc;
        let dir_size = |e: &ArchiveEntry| -> u64 {
            if e.is_dir {
                index.dir_stats.get(&e.path).map_or(0, |s| s.uncompressed)
            } else {
                e.uncompressed_size
            }
        };
        let dir_packed = |e: &ArchiveEntry| -> u64 {
            if e.is_dir {
                index.dir_stats.get(&e.path).map_or(0, |s| s.compressed)
            } else {
                e.compressed_size
            }
        };
        let ratio_of = |e: &ArchiveEntry| -> i32 {
            if e.is_dir {
                let st = index.dir_stats.get(&e.path);
                st.and_then(|s| archive::savings_pct(s.uncompressed, s.compressed))
                    .unwrap_or(i32::MIN)
            } else {
                e.savings_pct().unwrap_or(i32::MIN)
            }
        };

        rows.sort_by(|&a, &b| {
            let ea = &index.entries[a];
            let eb = &index.entries[b];
            // Folders always stay grouped above files.
            let dir_ord = eb.is_dir.cmp(&ea.is_dir);
            if dir_ord != std::cmp::Ordering::Equal {
                return dir_ord;
            }
            let ord = match sort_col {
                SortCol::Name => natural_cmp(&ea.name, &eb.name),
                SortCol::Size => dir_size(ea).cmp(&dir_size(eb)),
                SortCol::Packed => dir_packed(ea).cmp(&dir_packed(eb)),
                SortCol::Ratio => ratio_of(ea).cmp(&ratio_of(eb)),
                SortCol::Modified => ea.modified_key.cmp(&eb.modified_key),
            };
            let ord = if sort_asc { ord } else { ord.reverse() };
            ord.then_with(|| natural_cmp(&ea.name, &eb.name))
        });

        let visible_set: HashSet<usize> = rows.iter().copied().collect();
        self.visible_rows = rows;
        self.selected.retain(|idx| visible_set.contains(idx));
        if self.anchor.is_some_and(|a| !visible_set.contains(&a)) {
            self.anchor = None;
        }
        if self.preview_entry.is_some_and(|p| !visible_set.contains(&p)) {
            self.preview_entry = None;
        }
    }

    fn selected_paths(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .selected
            .iter()
            .filter_map(|&i| self.index.entries.get(i).map(|e| e.path.clone()))
            .collect();
        out.sort();
        out
    }

    fn selected_bytes(&self) -> u64 {
        self.selected
            .iter()
            .filter_map(|&i| self.index.entries.get(i))
            .map(|e| {
                if e.is_dir {
                    self.index
                        .dir_stats
                        .get(&e.path)
                        .map_or(0, |s| s.uncompressed)
                } else {
                    e.uncompressed_size
                }
            })
            .sum()
    }
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    while let (Some(&ac), Some(&bc)) = (ai.peek(), bi.peek()) {
        if ac.is_ascii_digit() && bc.is_ascii_digit() {
            let mut an = 0u64;
            let mut alen = 0usize;
            while let Some(&d) = ai.peek().filter(|d| d.is_ascii_digit()) {
                an = an.saturating_mul(10).saturating_add((d as u8 - b'0') as u64);
                alen += 1;
                ai.next();
            }
            let mut bn = 0u64;
            let mut blen = 0usize;
            while let Some(&d) = bi.peek().filter(|d| d.is_ascii_digit()) {
                bn = bn.saturating_mul(10).saturating_add((d as u8 - b'0') as u64);
                blen += 1;
                bi.next();
            }
            let ord = an.cmp(&bn).then_with(|| alen.cmp(&blen));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ac
                .to_lowercase()
                .cmp(bc.to_lowercase())
                .then_with(|| ac.cmp(&bc));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            ai.next();
            bi.next();
        }
    }
    ai.count().cmp(&bi.count())
}

fn entry_icon<'a>(icons: &'a Icons, entry: &ArchiveEntry, t: &Theme, selected: bool) -> (&'a Pixels, Color) {
    if entry.is_dir {
        return (&icons.folder, if selected { t.active_ink } else { t.muted });
    }
    let px = match entry.kind_hint() {
        Some(Kind::Image) => &icons.image,
        Some(Kind::Video) => &icons.film,
        Some(Kind::Audio) => &icons.audio_lines,
        Some(Kind::Archive) => &icons.archive,
        _ => &icons.file_text,
    };
    (px, if selected { t.active_ink } else { t.soft })
}

fn build_spans(excerpt: &str, lang: Option<syntax::Lang>, light: bool) -> Vec<Span> {
    let Some(l) = lang else {
        return Vec::new();
    };
    let theme = Theme::new(light, 300.);
    let mut spans = Vec::new();
    for tok in syntax::highlight(excerpt, l) {
        if tok.start < tok.end && tok.end <= excerpt.len() {
            spans.push(Span::new(tok.start, tok.end).color(syntax::token_color(tok.kind, &theme)));
        }
    }
    spans
}

fn ensure_preview(s: &mut State, doc_id: u64, entry_idx: usize) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
        return;
    };
    let Some(path) = d.path.clone() else { return };
    let Some(ar) = d.archive.as_mut() else { return };
    let Some(entry) = ar.index.entries.get(entry_idx).cloned() else {
        return;
    };
    if entry.is_dir {
        ar.preview_entry = Some(entry_idx);
        return;
    }
    ar.preview_entry = Some(entry_idx);
    if ar.preview_cache.contains_key(&entry_idx) {
        ar.preview_lru.retain(|&i| i != entry_idx);
        ar.preview_lru.push_back(entry_idx);
        return;
    }
    if !ar.preview_pending.insert(entry_idx) {
        return;
    }
    let idx_gen = ar.index_gen;
    std::thread::spawn(move || {
        let payload = archive::load_preview(&path, &entry);
        handle.update(move |s: &mut State, _| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                return;
            };
            let Some(ar) = d.archive.as_mut() else { return };
            if ar.index_gen != idx_gen {
                return;
            }
            ar.preview_pending.remove(&entry_idx);
            let cached = match payload {
                PreviewData::Image {
                    rgba,
                    width,
                    height,
                } => {
                    let (px, _, _) = px_from_rgba(rgba);
                    CachedPreview::Image { px, width, height }
                }
                PreviewData::Svg {
                    rgba,
                    dims,
                    text,
                    truncated,
                    render_error,
                } => {
                    let px = rgba.map(|(im, _, _)| {
                        let (p, w, h) = px_from_rgba(im);
                        (p, w as u32, h as u32)
                    });
                    let line_count = text.lines().count();
                    let excerpt: String = text
                        .lines()
                        .take(MAX_PREVIEW_LINES)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let spans_dark = build_spans(&excerpt, Some(syntax::Lang::Markup), false);
                    let spans_light = build_spans(&excerpt, Some(syntax::Lang::Markup), true);
                    CachedPreview::Svg {
                        px,
                        dims,
                        excerpt,
                        spans_dark,
                        spans_light,
                        truncated: truncated || line_count > MAX_PREVIEW_LINES,
                        render_error,
                    }
                }
                PreviewData::Text {
                    text,
                    lang,
                    truncated,
                } => {
                    let line_count = text.lines().count();
                    let excerpt: String = text.lines().take(MAX_PREVIEW_LINES).collect::<Vec<_>>().join("\n");
                    let spans_dark = build_spans(&excerpt, lang, false);
                    let spans_light = build_spans(&excerpt, lang, true);
                    CachedPreview::Text {
                        excerpt,
                        spans_dark,
                        spans_light,
                        truncated: truncated || line_count > MAX_PREVIEW_LINES,
                    }
                }
                PreviewData::Encrypted => CachedPreview::Encrypted,
                PreviewData::TooLarge { bytes } => CachedPreview::TooLarge { bytes },
                PreviewData::Binary { kind_label, bytes } => {
                    CachedPreview::Binary { kind_label, bytes }
                }
                PreviewData::Unsupported { reason } => CachedPreview::Unsupported { reason },
            };
            ar.cache_preview(entry_idx, cached);
        });
    });
}

fn select_entry(s: &mut State, doc_id: u64, entry_idx: usize, toggle: bool, range: bool, tx: &mut Tx) {
    let mut should_preview = true;
    {
        let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
            return;
        };
        let Some(ar) = d.archive.as_mut() else { return };
        ar.context_menu = None;
        if range {
            let range_bounds = ar.anchor.and_then(|anchor| {
                let a = ar.visible_rows.iter().position(|&r| r == anchor)?;
                let b = ar.visible_rows.iter().position(|&r| r == entry_idx)?;
                Some(if a <= b { (a, b) } else { (b, a) })
            });
            if let Some((lo, hi)) = range_bounds {
                ar.selected.clear();
                for &row_idx in &ar.visible_rows[lo..=hi] {
                    ar.selected.insert(row_idx);
                }
            } else {
                ar.selected.clear();
                ar.selected.insert(entry_idx);
                ar.anchor = Some(entry_idx);
            }
        } else if toggle {
            if ar.selected.remove(&entry_idx) {
                should_preview = false;
                if ar.preview_entry == Some(entry_idx) {
                    ar.preview_entry = ar.selected.iter().copied().next();
                }
            } else {
                ar.selected.insert(entry_idx);
            }
            ar.anchor = Some(entry_idx);
        } else {
            ar.selected.clear();
            ar.selected.insert(entry_idx);
            ar.anchor = Some(entry_idx);
        }
    }
    if should_preview {
        ensure_preview(s, doc_id, entry_idx);
    }
    tx.instant();
}

fn activate_entry(s: &mut State, doc_id: u64, entry_idx: usize, tx: &mut Tx) {
    let Some((path, is_dir, entry_path, entry)) = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| {
            let ar = d.archive.as_ref()?;
            let e = ar.index.entries.get(entry_idx)?;
            Some((d.path.clone()?, e.is_dir, e.path.clone(), e.clone()))
        })
    else {
        return;
    };
    if is_dir {
        navigate_dir(s, doc_id, entry_path, tx);
        return;
    }
    if entry.encrypted {
        s.message = "This entry is password-protected and can’t be opened or extracted.".into();
        return;
    }
    if entry.kind_hint().is_none() {
        extract_prompt(s, doc_id, vec![entry_idx], entry.parent.clone(), tx);
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let temp_dir = {
        let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
            return;
        };
        let Some(ar) = d.archive.as_mut() else { return };
        if ar.temp_dir.is_none() {
            match tempfile::Builder::new().prefix("filesmith-zip-").tempdir() {
                Ok(td) => ar.temp_dir = Some(Arc::new(td)),
                Err(e) => {
                    s.message = format!("Couldn’t prepare temp folder: {e}");
                    return;
                }
            }
        }
        ar.temp_dir.clone().unwrap()
    };
    let name = entry.name.clone();
    std::thread::spawn(move || {
        let res = archive::extract_single_to_temp(&path, &entry, temp_dir.path());
        handle.update(move |s: &mut State, tx: &mut Tx| match res {
            Ok(extracted) => {
                s.open_external(&[extracted]);
                s.reveal(tx);
            }
            Err(e) => s.message = format!("Couldn’t open {name}: {e}"),
        });
    });
}

fn go_up(s: &mut State, doc_id: u64, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) {
        d.find_open = false;
        d.find_input = TextEdit::new("");
        if let Some(ar) = d.archive.as_mut() {
            if ar.current_dir.is_empty() && !ar.flat_mode {
                return;
            }
            let parent = ar
                .current_dir
                .rsplit_once('/')
                .map_or("", |(p, _)| p)
                .to_owned();
            apply_dir_change(ar, parent, true);
            tx.instant();
        }
    }
}

fn apply_dir_change(ar: &mut ArchiveState, dir: String, push_history: bool) {
    if push_history && (ar.current_dir != dir || ar.flat_mode) {
        let prev = ar.current_dir.clone();
        ar.nav_back.push(prev);
        if ar.nav_back.len() > 64 {
            ar.nav_back.remove(0);
        }
        ar.nav_forward.clear();
    }
    ar.current_dir = dir;
    ar.flat_mode = false;
    ar.selected.clear();
    ar.anchor = None;
    ar.preview_entry = None;
    ar.context_menu = None;
    ar.address_editing = false;
    ar.nav_gen = ar.nav_gen.wrapping_add(1);
    ar.rebuild_rows("");
}

fn navigate_dir(s: &mut State, doc_id: u64, dir: String, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) {
        d.find_open = false;
        d.find_input = TextEdit::new("");
        if let Some(ar) = d.archive.as_mut() {
            apply_dir_change(ar, dir, true);
            tx.instant();
        }
    }
}

fn go_back(s: &mut State, doc_id: u64, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) {
        d.find_open = false;
        d.find_input = TextEdit::new("");
        if let Some(ar) = d.archive.as_mut()
            && let Some(prev) = ar.nav_back.pop()
        {
            let cur = ar.current_dir.clone();
            ar.nav_forward.push(cur);
            apply_dir_change(ar, prev, false);
            tx.instant();
        }
    }
}

fn go_forward(s: &mut State, doc_id: u64, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) {
        d.find_open = false;
        d.find_input = TextEdit::new("");
        if let Some(ar) = d.archive.as_mut()
            && let Some(next) = ar.nav_forward.pop()
        {
            let cur = ar.current_dir.clone();
            ar.nav_back.push(cur);
            apply_dir_change(ar, next, false);
            tx.instant();
        }
    }
}

pub(crate) fn open_address(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    if d.kind() != Kind::Archive {
        return;
    }
    let archive_path = d
        .path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(ar) = d.archive.as_mut() else { return };
    let value = if ar.current_dir.is_empty() {
        archive_path
    } else {
        ar.current_dir.clone()
    };
    ar.context_menu = None;
    d.find_open = false;
    ar.address_editing = true;
    ar.address_input = TextEdit::new(value);
    let len = ar.address_input.text.len();
    ar.address_input.set_selection(0, len);
    tx.focus("zip-address-input", false);
    tx.instant();
}

pub(crate) fn close_address(s: &mut State, tx: &mut Tx) {
    if let Some(ar) = s.doc_mut().and_then(|d| d.archive.as_mut()) {
        ar.address_editing = false;
        tx.instant();
    }
}

fn submit_address(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let raw = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_ref())
        .map(|ar| ar.address_input.text.trim().to_owned())
        .unwrap_or_default();
    let archive_path = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.path.clone());

    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        ar.address_editing = false;
    }

    if raw.is_empty() || raw == "/" {
        navigate_dir(s, doc_id, String::new(), tx);
        return;
    }

    // Strip file:// URI prefix if pasted from a file manager.
    let cleaned = if let Some(uri_path) = raw
        .strip_prefix("file://")
        .and_then(|_| url::Url::parse(&raw).ok())
        .and_then(|u| u.to_file_path().ok())
    {
        uri_path.to_string_lossy().into_owned()
    } else {
        raw.clone()
    };

    // If user pasted the exact current archive path, stay at root.
    if archive_path
        .as_ref()
        .is_some_and(|p| p.to_string_lossy() == cleaned)
    {
        navigate_dir(s, doc_id, String::new(), tx);
        return;
    }

    // Check `archive.zip::inner/path` syntax or direct internal path.
    let inner_candidate = cleaned
        .split_once("::")
        .map(|(_, inner)| inner)
        .unwrap_or(&cleaned)
        .replace('\\', "/")
        .trim_matches('/')
        .to_owned();

    let match_target = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_ref()?;
        if let Some(i) = ar.index.find_entry(&inner_candidate) {
            let e = &ar.index.entries[i];
            return Some((
                e.is_dir,
                if e.is_dir {
                    e.path.clone()
                } else {
                    e.parent.clone()
                },
                Some(i),
            ));
        }
        if ar.index.dir_stats.contains_key(&inner_candidate) {
            return Some((true, inner_candidate.clone(), None));
        }
        ar.index
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.path.eq_ignore_ascii_case(&inner_candidate))
            .map(|(i, e)| {
                (
                    e.is_dir,
                    if e.is_dir {
                        e.path.clone()
                    } else {
                        e.parent.clone()
                    },
                    Some(i),
                )
            })
    });

    if let Some((is_dir, dir_path, entry_opt)) = match_target {
        navigate_dir(s, doc_id, dir_path, tx);
        if !is_dir && let Some(entry_idx) = entry_opt {
            select_entry(s, doc_id, entry_idx, false, false, tx);
            tx.scroll_into_view(format!("zip-row-{doc_id}-{entry_idx}"));
        }
        return;
    }

    // Otherwise check if it's an external file path on disk (e.g. another ZIP or PDF).
    let ext_path = PathBuf::from(&cleaned);
    if ext_path.is_file() {
        s.open_external(&[ext_path]);
        s.reveal(tx);
        return;
    }

    s.message = format!("Not found in archive: {cleaned}");
    tx.instant();
}

fn copy_address(s: &mut State, doc_id: u64, full_disk_path: bool, tx: &mut Tx) {
    let Some(d) = s.docs.iter().find(|d| d.id == doc_id) else {
        return;
    };
    let Some(ar) = d.archive.as_ref() else { return };
    if full_disk_path {
        if let Some(p) = d.path.as_ref() {
            let value = if ar.current_dir.is_empty() {
                p.to_string_lossy().into_owned()
            } else {
                format!("{}::{}", p.to_string_lossy(), ar.current_dir)
            };
            tx.copy(value);
            feedback::copied(s, "Address copied", tx);
        }
    } else if ar.current_dir.is_empty() {
        if let Some(p) = d.path.as_ref() {
            tx.copy(p.to_string_lossy().into_owned());
            feedback::copied(s, "Archive path copied", tx);
        }
    } else {
        tx.copy(ar.current_dir.clone());
        feedback::copied(s, "Folder path copied", tx);
    }
}

fn set_sort(s: &mut State, doc_id: u64, col: SortCol, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id)
        && let Some(ar) = d.archive.as_mut()
    {
        if ar.sort_col == col {
            ar.sort_asc = !ar.sort_asc;
        } else {
            ar.sort_col = col;
            ar.sort_asc = matches!(col, SortCol::Name);
        }
        ar.rebuild_rows(&d.find_input.text);
        tx.instant();
    }
}

fn toggle_flat(s: &mut State, doc_id: u64, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id)
        && let Some(ar) = d.archive.as_mut()
    {
        ar.flat_mode = !ar.flat_mode;
        ar.selected.clear();
        ar.anchor = None;
        ar.preview_entry = None;
        ar.context_menu = None;
        ar.nav_gen = ar.nav_gen.wrapping_add(1);
        ar.rebuild_rows(&d.find_input.text);
        tx.instant();
    }
}

fn toggle_inspector(s: &mut State, doc_id: u64, w: f32, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id)
        && let Some(ar) = d.archive.as_mut()
    {
        let next = !ar.inspector_visible(w);
        ar.preview_open = Some(next);
        tx.animated();
    }
}

pub(crate) fn close_search(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    d.find_open = false;
    d.find_input = TextEdit::new("");
    if let Some(ar) = d.archive.as_mut() {
        ar.rebuild_rows("");
    }
    tx.instant();
}

pub(crate) fn sync_search(s: &mut State) {
    let Some(d) = s.doc_mut() else { return };
    let query = d.find_input.text.clone();
    if let Some(ar) = d.archive.as_mut()
        && ar.last_query != query.trim().to_ascii_lowercase()
    {
        ar.rebuild_rows(&query);
    }
}

fn current_extract_prefix(d: &Doc) -> String {
    let Some(ar) = d.archive.as_ref() else {
        return String::new();
    };
    if ar.flat_mode || !d.find_input.text.trim().is_empty() {
        String::new()
    } else {
        ar.current_dir.clone()
    }
}

fn extract_prompt(
    s: &mut State,
    doc_id: u64,
    selection: Vec<usize>,
    strip_prefix: String,
    tx: &mut Tx,
) {
    let Some(d) = s.docs.iter().find(|d| d.id == doc_id) else {
        return;
    };
    if d.archive.as_ref().is_some_and(|ar| ar.task.is_some()) {
        return;
    }
    let mut options = rune::FileDialogOptions::new();
    options.title = if selection.is_empty() {
        "Extract archive to…".into()
    } else if selection.len() == 1 {
        "Extract selected item to…".into()
    } else {
        format!("Extract {} items to…", selection.len())
    };
    options.directory = d
        .path
        .as_deref()
        .and_then(|p| p.parent())
        .map(Path::to_owned);
    tx.open_folder(options, move |s: &mut State, result, tx| match result {
        Ok(Some(dest)) => start_extract(s, doc_id, dest, selection, strip_prefix, tx),
        Err(e) => s.message = e.to_string(),
        _ => {}
    });
}

fn start_extract(
    s: &mut State,
    doc_id: u64,
    dest_dir: PathBuf,
    selection: Vec<usize>,
    strip_prefix: String,
    tx: &mut Tx,
) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, index, stem)) = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        Some((
            d.path.clone()?,
            d.archive.as_ref()?.index.clone(),
            d.stem_input.text.clone(),
        ))
    }) else {
        return;
    };
    let target = if selection.is_empty() {
        archive::suggested_extract_dir(&dest_dir, &stem)
    } else {
        dest_dir
    };
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        ar.task = Some(ArchiveTask {
            label: "Extracting".into(),
            detail: String::new(),
            done: 0,
            total: 1,
            cancel: cancel.clone(),
        });
    }
    tx.animated();
    let target_for_msg = target.clone();
    std::thread::spawn(move || {
        let h_prog = handle.clone();
        let mut last_tick = std::time::Instant::now();
        let res = archive::extract_entries(
            &path,
            &target,
            &index,
            &selection,
            &strip_prefix,
            &cancel,
            |done, total, name| {
                if done == 1 || done == total || last_tick.elapsed().as_millis() >= 60 {
                    last_tick = std::time::Instant::now();
                    let name = name.to_owned();
                    h_prog.update(move |s: &mut State, _| {
                        if let Some(task) = s
                            .docs
                            .iter_mut()
                            .find(|d| d.id == doc_id)
                            .and_then(|d| d.archive.as_mut()?.task.as_mut())
                        {
                            task.done = done;
                            task.total = total.max(1);
                            task.detail = name;
                        }
                    });
                }
            },
        );
        handle.update(move |s: &mut State, tx: &mut Tx| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.task = None;
            }
            match res {
                Ok(report) if report.cancelled => {
                    feedback::toast(s, "Extraction cancelled", tx);
                }
                Ok(report) => {
                    let mut note = format!(
                        "Extracted {} {} ({})",
                        report.files,
                        if report.files == 1 { "file" } else { "files" },
                        engine::format_bytes(report.bytes)
                    );
                    if report.skipped_encrypted > 0 {
                        note.push_str(&format!(
                            " · {} encrypted skipped",
                            report.skipped_encrypted
                        ));
                    }
                    if report.skipped_symlinks > 0 {
                        note.push_str(&format!(
                            " · {} symlink skipped",
                            report.skipped_symlinks
                        ));
                    }
                    if report.skipped_unsafe > 0 {
                        note.push_str(&format!(
                            " · {} unsafe path skipped",
                            report.skipped_unsafe
                        ));
                    }
                    feedback::toast(s, note, tx);
                    let _ = tx.reveal_path(target_for_msg);
                }
                Err(e) => s.message = e.to_string(),
            }
        });
    });
}

fn start_verify(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
        return;
    };
    let Some(path) = d.path.clone() else { return };
    let Some(ar) = d.archive.as_mut() else { return };
    if ar.task.is_some() {
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    ar.task = Some(ArchiveTask {
        label: "Verifying".into(),
        detail: String::new(),
        done: 0,
        total: ar.index.entries.len().max(1),
        cancel: cancel.clone(),
    });
    tx.animated();
    std::thread::spawn(move || {
        let h_prog = handle.clone();
        let mut last_tick = std::time::Instant::now();
        let res = archive::verify(&path, &cancel, |done, total, name| {
            if done == 1 || done == total || last_tick.elapsed().as_millis() >= 60 {
                last_tick = std::time::Instant::now();
                let name = name.to_owned();
                h_prog.update(move |s: &mut State, _| {
                    if let Some(task) = s
                        .docs
                        .iter_mut()
                        .find(|d| d.id == doc_id)
                        .and_then(|d| d.archive.as_mut()?.task.as_mut())
                    {
                        task.done = done;
                        task.total = total.max(1);
                        task.detail = name;
                    }
                });
            }
        });
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            else {
                return;
            };
            ar.task = None;
            match res {
                Ok(report) if report.cancelled => {
                    feedback::toast(s, "Verification cancelled", tx);
                }
                Ok(report) if report.errors.is_empty() => {
                    ar.verify_status = Some(VerifyStatus::Ok(
                        report.checked,
                        report.skipped_encrypted,
                    ));
                    let msg = if report.skipped_encrypted > 0 {
                        format!(
                            "Verified {} files ({} encrypted skipped)",
                            report.checked, report.skipped_encrypted
                        )
                    } else {
                        format!("All {} files verified", report.checked)
                    };
                    feedback::toast(s, msg, tx);
                }
                Ok(report) => {
                    let first = report
                        .errors
                        .first()
                        .map(|(n, e)| format!("{n}: {e}"))
                        .unwrap_or_else(|| "Integrity check failed".into());
                    ar.verify_status = Some(VerifyStatus::Failed(report.errors.len(), first.clone()));
                    s.message = format!(
                        "{} corrupt {}: {first}",
                        report.errors.len(),
                        if report.errors.len() == 1 {
                            "entry"
                        } else {
                            "entries"
                        }
                    );
                }
                Err(e) => s.message = e.to_string(),
            }
        });
    });
}

fn add_files_prompt_into(s: &mut State, doc_id: u64, target_dir: String, tx: &mut Tx) {
    let Some(d) = s.docs.iter().find(|d| d.id == doc_id) else {
        return;
    };
    if d.archive.as_ref().is_some_and(|ar| ar.task.is_some()) {
        return;
    }
    let mut options = rune::FileDialogOptions::new();
    options.title = if target_dir.is_empty() {
        "Add files to archive".into()
    } else {
        format!("Add files to {target_dir}/")
    };
    options.directory = d
        .path
        .as_deref()
        .and_then(|p| p.parent())
        .map(Path::to_owned);
    tx.open_files(options, move |s: &mut State, result, tx| match result {
        Ok(Some(files)) if !files.is_empty() => {
            let Some(handle) = s.handle.clone() else {
                return;
            };
            let Some(path) = s
                .docs
                .iter()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.path.clone())
            else {
                return;
            };
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.task = Some(ArchiveTask {
                    label: "Adding files".into(),
                    detail: format!("{} selected", files.len()),
                    done: 0,
                    total: 0,
                    cancel: Arc::new(AtomicBool::new(false)),
                });
            }
            tx.animated();
            let cancel = Arc::new(AtomicBool::new(false));
            if let Some(task) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut()?.task.as_mut())
            {
                task.cancel = cancel.clone();
            }
            std::thread::spawn(move || {
                let h_prog = handle.clone();
                let mut last_tick = std::time::Instant::now();
                let res = archive::add_files_with_progress(
                    &path,
                    &files,
                    &target_dir,
                    &cancel,
                    |done, total, name| {
                        if done == 1 || done == total || last_tick.elapsed().as_millis() >= 60 {
                            last_tick = std::time::Instant::now();
                            let name = name.to_owned();
                            h_prog.update(move |s: &mut State, _| {
                                if let Some(task) = s
                                    .docs
                                    .iter_mut()
                                    .find(|d| d.id == doc_id)
                                    .and_then(|d| d.archive.as_mut()?.task.as_mut())
                                {
                                    task.done = done;
                                    task.total = total.max(1);
                                    task.detail = name;
                                }
                            });
                        }
                    },
                )
                .and_then(|added| Ok((added, ArchiveIndex::read(&path)?)));
                handle.update(move |s: &mut State, tx: &mut Tx| {
                    let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                        return;
                    };
                    let query = d.find_input.text.clone();
                    if let Some(ar) = d.archive.as_mut() {
                        ar.task = None;
                        if let Ok((added, new_idx)) = res {
                            ar.replace_index(new_idx, &query);
                            feedback::toast(
                                s,
                                format!(
                                    "Added {added} {}",
                                    if added == 1 { "file" } else { "files" }
                                ),
                                tx,
                            );
                        } else if let Err(e) = res {
                            s.message = format!("Couldn’t update archive: {e}");
                        }
                    }
                });
            });
        }
        Err(e) => s.message = e.to_string(),
        _ => {}
    });
}

fn add_files_prompt(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let target_dir = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_ref())
        .map(|ar| ar.current_dir.clone())
        .unwrap_or_default();
    add_files_prompt_into(s, doc_id, target_dir, tx);
}

fn add_folder_prompt_into(s: &mut State, doc_id: u64, target_dir: String, tx: &mut Tx) {
    let Some(d) = s.docs.iter().find(|d| d.id == doc_id) else {
        return;
    };
    if d.archive.as_ref().is_some_and(|ar| ar.task.is_some()) {
        return;
    }
    let mut options = rune::FileDialogOptions::new();
    options.title = if target_dir.is_empty() {
        "Add folder to archive".into()
    } else {
        format!("Add folder to {target_dir}/")
    };
    options.directory = d
        .path
        .as_deref()
        .and_then(|p| p.parent())
        .map(Path::to_owned);
    tx.open_folder(options, move |s: &mut State, result, tx| match result {
        Ok(Some(folder)) => {
            let Some(handle) = s.handle.clone() else {
                return;
            };
            let Some(path) = s
                .docs
                .iter()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.path.clone())
            else {
                return;
            };
            let cancel = Arc::new(AtomicBool::new(false));
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.task = Some(ArchiveTask {
                    label: "Adding folder".into(),
                    detail: folder
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    done: 0,
                    total: 1,
                    cancel: cancel.clone(),
                });
            }
            tx.animated();
            std::thread::spawn(move || {
                let h_prog = handle.clone();
                let mut last_tick = std::time::Instant::now();
                let res = archive::add_files_with_progress(
                    &path,
                    &[folder],
                    &target_dir,
                    &cancel,
                    |done, total, name| {
                        if done == 1 || done == total || last_tick.elapsed().as_millis() >= 60 {
                            last_tick = std::time::Instant::now();
                            let name = name.to_owned();
                            h_prog.update(move |s: &mut State, _| {
                                if let Some(task) = s
                                    .docs
                                    .iter_mut()
                                    .find(|d| d.id == doc_id)
                                    .and_then(|d| d.archive.as_mut()?.task.as_mut())
                                {
                                    task.done = done;
                                    task.total = total.max(1);
                                    task.detail = name;
                                }
                            });
                        }
                    },
                )
                .and_then(|added| Ok((added, ArchiveIndex::read(&path)?)));
                handle.update(move |s: &mut State, tx: &mut Tx| {
                    let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                        return;
                    };
                    let query = d.find_input.text.clone();
                    if let Some(ar) = d.archive.as_mut() {
                        ar.task = None;
                        match res {
                            Ok((added, new_idx)) => {
                                ar.replace_index(new_idx, &query);
                                feedback::toast(
                                    s,
                                    format!(
                                        "Added {added} {}",
                                        if added == 1 { "item" } else { "items" }
                                    ),
                                    tx,
                                );
                            }
                            Err(e) => s.message = format!("Couldn’t add folder: {e}"),
                        }
                    }
                });
            });
        }
        Err(e) => s.message = e.to_string(),
        _ => {}
    });
}

fn open_rename(s: &mut State, doc_id: u64, entry_idx: usize, tx: &mut Tx) {
    let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    else {
        return;
    };
    if ar.task.is_some() {
        return;
    }
    let Some(entry) = ar.index.entries.get(entry_idx) else {
        return;
    };
    let mut input = TextEdit::new(entry.name.clone());
    // Select stem before extension for files (standard desktop UX).
    let sel_end = if !entry.is_dir
        && let Some(dot) = entry.name.rfind('.')
        && dot > 0
    {
        dot
    } else {
        entry.name.len()
    };
    input.set_selection(0, sel_end);
    ar.context_menu = None;
    ar.rename_dialog = Some(RenameDialog {
        old_path: entry.path.clone(),
        old_name: entry.name.clone(),
        is_dir: entry.is_dir,
        input,
        error: None,
    });
    tx.focus("zip-rename-input", false);
    tx.animated();
}

fn submit_rename(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, old_path, new_name)) = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_ref()?;
        let dlg = ar.rename_dialog.as_ref()?;
        Some((
            d.path.clone()?,
            dlg.old_path.clone(),
            dlg.input.text.trim().to_owned(),
        ))
    }) else {
        return;
    };
    if new_name.is_empty() || new_name.contains(['/', '\\', '\0']) || new_name == "." || new_name == ".." {
        if let Some(dlg) = s
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.archive.as_mut()?.rename_dialog.as_mut())
        {
            dlg.error = Some("Enter a valid filename without slashes.".into());
        }
        return;
    }
    let new_path = match old_path.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/{new_name}"),
        None => new_name.clone(),
    };
    if new_path == old_path {
        if let Some(ar) = s
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.archive.as_mut())
        {
            ar.rename_dialog = None;
        }
        tx.animated();
        return;
    }
    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        ar.rename_dialog = None;
        ar.task = Some(ArchiveTask {
            label: "Renaming".into(),
            detail: new_name.clone(),
            done: 0,
            total: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }
    tx.animated();
    std::thread::spawn(move || {
        let res = archive::rename_entry(&path, &old_path, &new_path)
            .and_then(|_| ArchiveIndex::read(&path));
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                return;
            };
            let query = d.find_input.text.clone();
            if let Some(ar) = d.archive.as_mut() {
                ar.task = None;
                match res {
                    Ok(new_idx) => {
                        ar.replace_index(new_idx, &query);
                        feedback::toast(s, format!("Renamed to {new_name}"), tx);
                    }
                    Err(e) => s.message = format!("Couldn’t rename: {e}"),
                }
            }
        });
    });
}

pub(crate) fn open_new_folder(s: &mut State, tx: &mut Tx) {
    let Some(doc_id) = s.doc().filter(|d| d.kind() == Kind::Archive).map(|d| d.id) else {
        return;
    };
    let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    else {
        return;
    };
    if ar.task.is_some() {
        return;
    }
    ar.context_menu = None;
    ar.new_folder_dialog = Some(NewFolderDialog {
        parent_dir: ar.current_dir.clone(),
        input: TextEdit::new(""),
        error: None,
    });
    tx.focus("zip-new-folder-input", false);
    tx.animated();
}

fn submit_new_folder(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, parent_dir, name)) = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_ref()?;
        let dlg = ar.new_folder_dialog.as_ref()?;
        Some((
            d.path.clone()?,
            dlg.parent_dir.clone(),
            dlg.input.text.trim().to_owned(),
        ))
    }) else {
        return;
    };
    if name.is_empty() || name.contains('\0') || name.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        if let Some(dlg) = s
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.archive.as_mut()?.new_folder_dialog.as_mut())
        {
            dlg.error = Some("Enter a valid folder name.".into());
        }
        return;
    }
    let full_dir = if parent_dir.is_empty() {
        name.clone()
    } else {
        format!("{parent_dir}/{name}")
    };
    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        ar.new_folder_dialog = None;
        ar.task = Some(ArchiveTask {
            label: "Creating folder".into(),
            detail: name.clone(),
            done: 0,
            total: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }
    tx.animated();
    std::thread::spawn(move || {
        let res = archive::create_directory(&path, &full_dir)
            .and_then(|_| ArchiveIndex::read(&path));
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                return;
            };
            let query = d.find_input.text.clone();
            if let Some(ar) = d.archive.as_mut() {
                ar.task = None;
                match res {
                    Ok(new_idx) => {
                        ar.replace_index(new_idx, &query);
                        feedback::toast(s, format!("Created folder {name}"), tx);
                    }
                    Err(e) => s.message = format!("Couldn’t create folder: {e}"),
                }
            }
        });
    });
}

fn open_comment_dialog(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    else {
        return;
    };
    if ar.task.is_some() {
        return;
    }
    ar.comment_dialog = Some(CommentDialog {
        input: TextEdit::new(ar.index.comment.clone()),
        error: None,
    });
    tx.focus("zip-comment-edit", false);
    tx.animated();
}

fn submit_comment(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, comment)) = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_ref()?;
        let dlg = ar.comment_dialog.as_ref()?;
        Some((d.path.clone()?, dlg.input.text.clone()))
    }) else {
        return;
    };
    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        ar.comment_dialog = None;
        ar.task = Some(ArchiveTask {
            label: "Saving comment".into(),
            detail: String::new(),
            done: 0,
            total: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        });
    }
    tx.animated();
    std::thread::spawn(move || {
        let res = archive::set_archive_comment(&path, &comment)
            .and_then(|_| ArchiveIndex::read(&path));
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                return;
            };
            let query = d.find_input.text.clone();
            if let Some(ar) = d.archive.as_mut() {
                ar.task = None;
                match res {
                    Ok(new_idx) => {
                        ar.replace_index(new_idx, &query);
                        feedback::toast(s, "Comment saved", tx);
                    }
                    Err(e) => s.message = format!("Couldn’t save comment: {e}"),
                }
            }
        });
    });
}

fn confirm_delete_selected(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    else {
        return;
    };
    if ar.task.is_some() || ar.selected.is_empty() {
        return;
    }
    ar.confirm_delete = Some(ar.selected_paths());
    tx.animated();
}

fn execute_delete(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, to_remove)) = s.docs.iter_mut().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_mut()?;
        let paths = ar.confirm_delete.take()?;
        ar.task = Some(ArchiveTask {
            label: "Removing".into(),
            detail: format!("{} selected", paths.len()),
            done: 0,
            total: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        Some((d.path.clone()?, paths))
    }) else {
        return;
    };
    tx.animated();
    std::thread::spawn(move || {
        let res = archive::remove_entries(&path, &to_remove)
            .and_then(|removed| Ok((removed, ArchiveIndex::read(&path)?)));
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
                return;
            };
            let query = d.find_input.text.clone();
            if let Some(ar) = d.archive.as_mut() {
                ar.task = None;
                match res {
                    Ok((removed, new_idx)) => {
                        ar.replace_index(new_idx, &query);
                        feedback::toast(
                            s,
                            format!(
                                "Removed {removed} {}",
                                if removed == 1 { "entry" } else { "entries" }
                            ),
                            tx,
                        );
                    }
                    Err(e) => s.message = format!("Couldn’t remove entries: {e}"),
                }
            }
        });
    });
}

pub(crate) struct CreateDialog {
    pub files: Vec<PathBuf>,
    pub total_bytes: u64,
    pub method: archive::CreateMethod,
    pub level: u8,
    pub skip_compressed_media: bool,
    pub zip64: bool,
    pub comment: TextEdit,
    pub busy: bool,
    pub error: Option<String>,
}

impl CreateDialog {
    pub(crate) fn new(files: Vec<PathBuf>) -> Self {
        let total_bytes = files
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        Self {
            files,
            total_bytes,
            method: archive::CreateMethod::Deflate,
            level: 6,
            skip_compressed_media: true,
            zip64: false,
            comment: TextEdit::new(""),
            busy: false,
            error: None,
        }
    }
}

pub(crate) fn create_new(s: &mut State, tx: &mut Tx) {
    let mut pick = rune::FileDialogOptions::new();
    pick.title = "Choose files for new ZIP archive".into();
    pick.directory = s
        .doc()
        .filter(|d| !d.video.remote())
        .and_then(|d| d.path.as_deref()?.parent().map(Path::to_owned));
    tx.open_files(pick, |s: &mut State, result, tx| match result {
        Ok(Some(files)) if !files.is_empty() => {
            s.archive_create = Some(CreateDialog::new(files));
            tx.animated();
        }
        Err(e) => s.message = e.to_string(),
        _ => {}
    });
}

fn submit_create(s: &mut State, tx: &mut Tx) {
    let Some(dlg) = s.archive_create.as_ref() else {
        return;
    };
    if dlg.busy {
        return;
    }
    let files = dlg.files.clone();
    let opts = archive::CreateOptions {
        method: dlg.method,
        level: dlg.level,
        skip_compressed_media: dlg.skip_compressed_media,
        zip64: dlg.zip64,
        comment: dlg.comment.text.clone(),
    };
    let mut save = rune::FileDialogOptions::new().filter("ZIP archive", &["zip"]);
    save.title = "Save ZIP archive".into();
    save.file_name = Some("Archive.zip".into());
    save.directory = files.first().and_then(|p| p.parent().map(Path::to_owned));
    tx.save_file(save, move |s: &mut State, result, tx| match result {
        Ok(Some(mut dest)) => {
            if engine::extension(&dest) != "zip" {
                dest.as_mut_os_string().push(".zip");
            }
            if let Some(d) = s.archive_create.as_mut() {
                d.busy = true;
                d.error = None;
            }
            let Some(handle) = s.handle.clone() else {
                return;
            };
            tx.animated();
            std::thread::spawn(move || {
                let res = archive::create_archive_with_options(&dest, &files, &opts);
                handle.update(move |s: &mut State, tx: &mut Tx| match res {
                    Ok(count) => {
                        s.archive_create = None;
                        s.open_external(&[dest]);
                        s.reveal(tx);
                        feedback::toast(
                            s,
                            format!(
                                "Created archive with {count} {}",
                                if count == 1 { "file" } else { "files" }
                            ),
                            tx,
                        );
                    }
                    Err(e) => {
                        if let Some(d) = s.archive_create.as_mut() {
                            d.busy = false;
                            d.error = Some(format!("Couldn’t create archive: {e}"));
                        } else {
                            s.message = format!("Couldn’t create archive: {e}");
                        }
                    }
                });
            });
        }
        Err(e) => {
            if let Some(d) = s.archive_create.as_mut() {
                d.error = Some(e.to_string());
            }
        }
        _ => {}
    });
}

pub(crate) fn create_dialog_key(s: &mut State, key: &Key, tx: &mut Tx) -> bool {
    match key {
        Key::Escape => {
            s.archive_create = None;
            tx.animated();
            true
        }
        Key::Command('q') => {
            tx.request_quit();
            true
        }
        _ => false,
    }
}

pub(crate) fn create_dialog(s: &State, t: &Theme, width: f32, height: f32) -> El {
    let Some(dlg) = s.archive_create.as_ref() else {
        return el().size(0., 0.);
    };
    let count = dlg.files.len();
    let subtitle = format!(
        "{count} {} · {}",
        if count == 1 { "file" } else { "files" },
        engine::format_bytes(dlg.total_bytes)
    );
    let is_deflate = dlg.method == archive::CreateMethod::Deflate;
    let level = dlg.level;
    let skip_media = dlg.skip_compressed_media;
    let zip64 = dlg.zip64;
    let busy = dlg.busy;
    let dialog_w = (width - 48.).min(452.);

    let seg_btn = |key: &'static str, label: &'static str, active: bool| -> El {
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .cursor(Cursor::Pointer)
            .grow(1.)
            .h(30.)
            .center()
            .radius(6.)
            .fill(if active { t.active_bg } else { Color::TRANSPARENT })
            .border(1., if active { t.edge } else { Color::TRANSPARENT })
            .hover(if active { t.active_bg } else { t.hover })
            .child(t.label(
                label,
                13.,
                if active { 600. } else { 400. },
                if active { t.ink } else { t.muted },
            ))
    };

    let toggle_row = |key: &'static str, label: &'static str, desc: &'static str, on: bool| -> El {
        let knob_color = if on && !t.light {
            color("#0c0d14")
        } else {
            color("#ffffff")
        };
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .checked(on)
            .label(label)
            .cursor(Cursor::Pointer)
            .w_full()
            .py(6.)
            .px(8.)
            .gap(10.)
            .center_y()
            .radius(7.)
            .hover(t.hover)
            .child(
                col()
                    .grow(1.)
                    .gap(1.)
                    .child(t.label(label, 13., 500., t.ink))
                    .child(t.label(desc, 11.5, 400., t.soft)),
            )
            .child(
                row()
                    .size(34., 20.)
                    .px(2.)
                    .center_y()
                    .radius(10.)
                    .fill(if on { t.accent } else { t.line })
                    .border(1., if on { t.accent } else { t.edge })
                    .child(if on { el().grow(1.) } else { el().size(0., 0.) })
                    .child(el().size(14., 14.).radius(7.).fill(knob_color)),
            )
    };

    let mut body = col()
        .w_full()
        .gap(14.)
        .child(
            col()
                .w_full()
                .gap(6.)
                .child(t.label("Compression method", 12., 500., t.muted))
                .child(
                    row()
                        .w_full()
                        .px(3.)
                        .py(3.)
                        .gap(3.)
                        .radius(8.)
                        .fill(t.field)
                        .border(1., t.line)
                        .child(seg_btn("cr-deflate", "Deflate", is_deflate).on_press(
                            |s: &mut State, tx: &mut Tx| {
                                if let Some(d) = s.archive_create.as_mut() {
                                    d.method = archive::CreateMethod::Deflate;
                                }
                                tx.instant();
                            },
                        ))
                        .child(seg_btn("cr-store", "Store (none)", !is_deflate).on_press(
                            |s: &mut State, tx: &mut Tx| {
                                if let Some(d) = s.archive_create.as_mut() {
                                    d.method = archive::CreateMethod::Store;
                                }
                                tx.instant();
                            },
                        )),
                ),
        );

    if is_deflate {
        let lvl_caption = if level == 0 {
            "Level 0 (none)".to_owned()
        } else {
            format!("Level {level}")
        };
        body = body.child(
            col()
                .w_full()
                .gap(6.)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(t.label("Compression level", 12., 500., t.muted))
                        .child(el().grow(1.))
                        .child(t.mono(lvl_caption, 12., 500., t.ink)),
                )
                .child(
                    row()
                        .w_full()
                        .px(3.)
                        .py(3.)
                        .gap(3.)
                        .radius(8.)
                        .fill(t.field)
                        .border(1., t.line)
                        .child(seg_btn("cr-lvl-1", "Fast (1)", (1..=3).contains(&level)).on_press(
                            |s: &mut State, tx: &mut Tx| {
                                if let Some(d) = s.archive_create.as_mut() {
                                    d.level = 1;
                                }
                                tx.instant();
                            },
                        ))
                        .child(
                            seg_btn("cr-lvl-6", "Balanced (6)", (4..=7).contains(&level)).on_press(
                                |s: &mut State, tx: &mut Tx| {
                                    if let Some(d) = s.archive_create.as_mut() {
                                        d.level = 6;
                                    }
                                    tx.instant();
                                },
                            ),
                        )
                        .child(seg_btn("cr-lvl-9", "Best (9)", level >= 8).on_press(
                            |s: &mut State, tx: &mut Tx| {
                                if let Some(d) = s.archive_create.as_mut() {
                                    d.level = 9;
                                }
                                tx.instant();
                            },
                        ))
                        .child(
                            row()
                                .center_y()
                                .gap(2.)
                                .pl(4.)
                                .child(
                                    t.icon_btn("cr-lvl-dec", "Lower level", &s.icons.minus, false)
                                        .size(26., 26.)
                                        .on_press(|s: &mut State, tx: &mut Tx| {
                                            if let Some(d) = s.archive_create.as_mut()
                                                && d.level > 0
                                            {
                                                d.level -= 1;
                                            }
                                            tx.instant();
                                        }),
                                )
                                .child(
                                    t.icon_btn("cr-lvl-inc", "Higher level", &s.icons.plus, false)
                                        .size(26., 26.)
                                        .on_press(|s: &mut State, tx: &mut Tx| {
                                            if let Some(d) = s.archive_create.as_mut()
                                                && d.level < 9
                                            {
                                                d.level += 1;
                                            }
                                            tx.instant();
                                        }),
                                ),
                        ),
                ),
        );
    }

    body = body
        .child(
            col()
                .w_full()
                .gap(2.)
                .child(
                    toggle_row(
                        "cr-skip-media",
                        "Store already-compressed files",
                        "Skips recompressing JPG, PNG, MP4, FLAC, and ZIP files.",
                        skip_media,
                    )
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(d) = s.archive_create.as_mut() {
                            d.skip_compressed_media = !d.skip_compressed_media;
                        }
                        tx.instant();
                    }),
                )
                .child(
                    toggle_row(
                        "cr-zip64",
                        "ZIP64 headers",
                        "Required for archives or single files larger than 4 GB.",
                        zip64,
                    )
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        if let Some(d) = s.archive_create.as_mut() {
                            d.zip64 = !d.zip64;
                        }
                        tx.instant();
                    }),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(6.)
                .child(t.label("Comment (optional)", 12., 500., t.muted))
                .child(
                    row()
                        .w_full()
                        .h(34.)
                        .px(10.)
                        .center_y()
                        .radius(7.)
                        .fill(t.field)
                        .border(1., t.edge)
                        .child(
                            text_input(&dlg.comment, ui::sans(13., 400.).lh(18.))
                                .key("cr-comment-input")
                                .single_line()
                                .label("Archive comment")
                                .placeholder("Add an archive comment…", t.soft)
                                .grow(1.)
                                .h(20.)
                                .color(t.ink)
                                .on_edit(|s: &mut State| {
                                    &mut s
                                        .archive_create
                                        .as_mut()
                                        .expect("create dialog open")
                                        .comment
                                })
                                .on_submit(submit_create),
                        ),
                ),
        );

    if let Some(err) = &dlg.error {
        body = body.child(t.label(err, 12.5, 500., t.bad).wrap());
    }

    let panel = ui::floating(col().key("zip-create-dialog"))
        .modal(true, |s: &mut State| s.archive_create = None)
        .w(dialog_w)
        .padding(22.)
        .gap(16.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(
            col()
                .w_full()
                .gap(2.)
                .child(t.label("New ZIP archive", 19., 600., t.ink))
                .child(t.label(subtitle, 13., 400., t.soft)),
        )
        .child(body)
        .child(
            row()
                .w_full()
                .pt(4.)
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("cr-cancel", "Cancel", &s.icons.x, false)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            s.archive_create = None;
                            tx.animated();
                        }),
                )
                .child(el().grow(1.))
                .child(
                    t.primary_icon_btn(
                        "cr-submit",
                        if busy { "Creating…" } else { "Create ZIP…" },
                        &s.icons.archive,
                    )
                    .h(36.)
                    .on_press(submit_create),
                ),
        );

    col()
        .key("zip-create-scrim")
        .size(width, height)
        .absolute(0., 0.)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
        .child(panel)
}

fn clear_selection(s: &mut State, doc_id: u64, tx: &mut Tx) {
    if let Some(ar) = s
        .docs
        .iter_mut()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_mut())
    {
        if ar.selected.is_empty() && ar.preview_entry.is_none() && ar.context_menu.is_none() {
            return;
        }
        ar.selected.clear();
        ar.anchor = None;
        ar.preview_entry = None;
        ar.context_menu = None;
        tx.instant();
    }
}

fn copy_entry_text(s: &mut State, doc_id: u64, entry_idx: usize, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some((path, entry)) = s.docs.iter().find(|d| d.id == doc_id).and_then(|d| {
        let ar = d.archive.as_ref()?;
        Some((d.path.clone()?, ar.index.entries.get(entry_idx)?.clone()))
    }) else {
        return;
    };
    let _ = tx;
    std::thread::spawn(move || {
        let res = archive::read_entry_text(&path, &entry, archive::MAX_COPY_TEXT_BYTES);
        handle.update(move |s: &mut State, tx: &mut Tx| match res {
            Ok(text) => {
                let bytes = text.len() as u64;
                tx.copy(text);
                feedback::copied(s, &format!("Copied {}", engine::format_bytes(bytes)), tx);
            }
            Err(e) => s.message = e.to_string(),
        });
    });
}

fn copy_selected_paths(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let paths = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_ref())
        .map(ArchiveState::selected_paths)
        .unwrap_or_default();
    if paths.is_empty() {
        copy_address(s, doc_id, true, tx);
        return;
    }
    let count = paths.len();
    tx.copy(paths.join("\n"));
    if count == 1 {
        feedback::copied(s, "Path copied", tx);
    } else {
        feedback::copied(s, &format!("Copied {count} paths"), tx);
    }
}

fn copy_entry_path(s: &mut State, doc_id: u64, entry_idx: usize, tx: &mut Tx) {
    if let Some(entry_path) = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_ref()?.index.entries.get(entry_idx))
        .map(|e| e.path.clone())
    {
        tx.copy(entry_path);
        feedback::copied(s, "Path copied", tx);
    }
}

fn copy_entry_crc(s: &mut State, doc_id: u64, entry_idx: usize, tx: &mut Tx) {
    if let Some(crc) = s
        .docs
        .iter()
        .find(|d| d.id == doc_id)
        .and_then(|d| d.archive.as_ref()?.index.entries.get(entry_idx))
        .map(|e| format!("{:08x}", e.crc32))
    {
        tx.copy(crc);
        feedback::copied(s, "CRC-32 copied", tx);
    }
}

pub(crate) fn key(s: &mut State, key: &Key, mods: rune::Mods, tx: &mut Tx) -> bool {
    let Some(doc_id) = s.doc().filter(|d| d.kind() == Kind::Archive).map(|d| d.id) else {
        return false;
    };
    if matches!(key, Key::Command('q')) {
        tx.request_quit();
        return true;
    }
    let has_menu = s
        .doc()
        .and_then(|d| d.archive.as_ref())
        .is_some_and(|ar| ar.context_menu.is_some());
    if has_menu {
        if matches!(key, Key::Escape) {
            if let Some(ar) = s.doc_mut().and_then(|d| d.archive.as_mut()) {
                ar.context_menu = None;
            }
            tx.instant();
        }
        return true;
    }
    let active_dlg = s.doc().and_then(|d| {
        let ar = d.archive.as_ref()?;
        if ar.rename_dialog.is_some() {
            Some("rename")
        } else if ar.new_folder_dialog.is_some() {
            Some("new_folder")
        } else if ar.comment_dialog.is_some() {
            Some("comment")
        } else {
            None
        }
    });
    if let Some(kind) = active_dlg {
        if matches!(key, Key::Escape) {
            if let Some(ar) = s.doc_mut().and_then(|d| d.archive.as_mut()) {
                match kind {
                    "rename" => ar.rename_dialog = None,
                    "new_folder" => ar.new_folder_dialog = None,
                    _ => ar.comment_dialog = None,
                }
            }
            tx.animated();
            return true;
        }
        return false;
    }
    let confirming = s
        .doc()
        .and_then(|d| d.archive.as_ref())
        .is_some_and(|ar| ar.confirm_delete.is_some());
    if confirming {
        match key {
            Key::Escape => {
                if let Some(ar) = s.doc_mut().and_then(|d| d.archive.as_mut()) {
                    ar.confirm_delete = None;
                }
                tx.animated();
            }
            Key::Enter => execute_delete(s, doc_id, tx),
            _ => {}
        }
        return true;
    }
    match key {
        Key::Escape if s.doc().is_some_and(|d| !d.find_open) => {
            let has_any = s.doc().and_then(|d| d.archive.as_ref()).is_some_and(|ar| {
                !ar.selected.is_empty() || ar.preview_entry.is_some()
            });
            if has_any {
                clear_selection(s, doc_id, tx);
                return true;
            }
            false
        }
        Key::Command('c') => {
            if mods.shift {
                copy_selected_paths(s, doc_id, tx);
            } else {
                let single_text = s.doc().and_then(|d| {
                    let ar = d.archive.as_ref()?;
                    if ar.selected.len() != 1 {
                        return None;
                    }
                    let &idx = ar.selected.iter().next()?;
                    let e = ar.index.entries.get(idx)?;
                    (!e.is_dir && !e.encrypted && archive::looks_like_text(&e.name)).then_some(idx)
                });
                if let Some(idx) = single_text {
                    copy_entry_text(s, doc_id, idx, tx);
                } else {
                    copy_selected_paths(s, doc_id, tx);
                }
            }
            true
        }
        Key::Command('a') => {
            if let Some(ar) = s.doc_mut().and_then(|d| d.archive.as_mut()) {
                ar.selected = ar.visible_rows.iter().copied().collect();
                if ar.anchor.is_none() {
                    ar.anchor = ar.visible_rows.first().copied();
                }
                tx.instant();
            }
            true
        }
        Key::Command('e') => {
            let (sel, prefix) = s
                .doc()
                .map(|d| {
                    let sel: Vec<usize> = d
                        .archive
                        .as_ref()
                        .map(|ar| ar.selected.iter().copied().collect())
                        .unwrap_or_default();
                    let p = if sel.is_empty() {
                        String::new()
                    } else {
                        current_extract_prefix(d)
                    };
                    (sel, p)
                })
                .unwrap_or_default();
            extract_prompt(s, doc_id, sel, prefix, tx);
            true
        }
        Key::Left if mods.alt && !mods.ctrl && !mods.cmd => {
            go_back(s, doc_id, tx);
            true
        }
        Key::Right if mods.alt && !mods.ctrl && !mods.cmd => {
            go_forward(s, doc_id, tx);
            true
        }
        Key::Function(2) => {
            let target = s.doc().and_then(|d| {
                let ar = d.archive.as_ref()?;
                if ar.selected.len() == 1 {
                    ar.selected.iter().copied().next()
                } else {
                    None
                }
            });
            if let Some(idx) = target {
                open_rename(s, doc_id, idx, tx);
            }
            true
        }
        Key::Backspace => {
            go_up(s, doc_id, tx);
            true
        }
        Key::Delete => {
            confirm_delete_selected(s, doc_id, tx);
            true
        }
        Key::Text(c) if c == " " && !mods.ctrl && !mods.cmd && !mods.alt => {
            toggle_inspector(s, doc_id, s.window_w.get(), tx);
            true
        }
        Key::Text(c) if c.eq_ignore_ascii_case("t") && !mods.ctrl && !mods.cmd && !mods.alt => {
            start_verify(s, doc_id, tx);
            true
        }
        Key::Text(c) if c.eq_ignore_ascii_case("l") && !mods.ctrl && !mods.cmd && !mods.alt => {
            toggle_flat(s, doc_id, tx);
            true
        }
        Key::Enter => {
            let target = s.doc().and_then(|d| {
                let ar = d.archive.as_ref()?;
                ar.anchor.or_else(|| ar.visible_rows.first().copied())
            });
            if let Some(entry_idx) = target {
                activate_entry(s, doc_id, entry_idx, tx);
            }
            true
        }
        Key::Up | Key::Down => {
            let down = matches!(key, Key::Down);
            let next = s.doc().and_then(|d| {
                let ar = d.archive.as_ref()?;
                if ar.visible_rows.is_empty() {
                    return None;
                }
                let cur_pos = ar
                    .anchor
                    .and_then(|a| ar.visible_rows.iter().position(|&r| r == a));
                let target_pos = match cur_pos {
                    None => {
                        if down {
                            0
                        } else {
                            ar.visible_rows.len() - 1
                        }
                    }
                    Some(p) if down => (p + 1).min(ar.visible_rows.len() - 1),
                    Some(p) => p.saturating_sub(1),
                };
                Some(ar.visible_rows[target_pos])
            });
            if let Some(entry_idx) = next {
                select_entry(s, doc_id, entry_idx, false, mods.shift, tx);
                tx.scroll_into_view(format!("zip-row-{doc_id}-{entry_idx}"));
            }
            true
        }
        Key::Home | Key::End => {
            let last = matches!(key, Key::End);
            let next = s.doc().and_then(|d| {
                let ar = d.archive.as_ref()?;
                if ar.visible_rows.is_empty() {
                    return None;
                }
                let pos = if last { ar.visible_rows.len() - 1 } else { 0 };
                Some(ar.visible_rows[pos])
            });
            if let Some(entry_idx) = next {
                select_entry(s, doc_id, entry_idx, false, mods.shift, tx);
                tx.scroll_into_view(format!("zip-row-{doc_id}-{entry_idx}"));
            }
            true
        }
        _ => false,
    }
}

pub(crate) fn reader(s: &State, d: &Doc, t: &Theme, width: f32, height: f32) -> El {
    let Some(ar) = d.archive.as_ref() else {
        return col().size(width, height).center().child(
            t.label("Opening archive…", 14., 400., t.soft),
        );
    };
    let doc_id = d.id;
    let show_inspector = ar.inspector_visible(width) && width >= 540.;
    let inspector_w = if show_inspector {
        INSPECTOR_W.min((width - 280.).max(220.))
    } else {
        0.
    };
    let table_w = (width - inspector_w).max(240.);
    let body_h = (height - TOOLBAR_H - STATUS_H).max(120.);
    let list_h = (body_h - HEADER_H).max(60.);

    let mut stage = col()
        .key(format!("archive-stage-{doc_id}"))
        .size(width, height)
        .fill(t.bg)
        .child(toolbar(s, d, ar, t, width, show_inspector))
        .child(
            row()
                .w(width)
                .h(body_h)
                .child(file_table(s, d, ar, t, table_w, body_h, list_h))
                .child(if show_inspector {
                    inspector_pane(s, d, ar, t, inspector_w, body_h)
                } else {
                    el().size(0., 0.)
                }),
        )
        .child(status_bar(s, d, ar, t, width));

    if let Some((ref target, mx, my)) = ar.context_menu {
        stage = stage.child(entry_menu(
            s,
            doc_id,
            ar,
            target.clone(),
            mx,
            my,
            t,
            width,
            height,
        ));
    }
    if let Some(paths) = &ar.confirm_delete {
        stage = stage.child(delete_dialog(s, doc_id, ar, paths, t, width, height));
    }
    if let Some(dlg) = &ar.rename_dialog {
        stage = stage.child(rename_dialog_view(s, doc_id, dlg, t, width, height));
    }
    if let Some(dlg) = &ar.new_folder_dialog {
        stage = stage.child(new_folder_dialog_view(s, doc_id, dlg, t, width, height));
    }
    if let Some(dlg) = &ar.comment_dialog {
        stage = stage.child(comment_dialog_view(s, doc_id, dlg, t, width, height));
    }
    stage
}

fn ui_btn(
    key: impl Into<String>,
    t: &Theme,
    icon: &Pixels,
    label: &str,
    primary: bool,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .focusable(true)
        .label(label.to_string())
        .cursor(Cursor::Pointer)
        .h(28.)
        .px(10.)
        .gap(6.)
        .center_y()
        .radius(7.)
        .fill(if primary { t.action_bg } else { t.field })
        .border(1., if primary { t.action_bg } else { t.edge })
        .hover(if primary { t.action_hover } else { t.hover })
        .press(if primary { t.action_hover } else { t.line })
        .press_scale(0.98)
        .press_motion(ui::ease(0.08), ui::ease(0.14))
        .child(t.icon(
            icon,
            13.5,
            if primary { t.action_ink } else { t.muted },
        ))
        .child(t.label(
            label,
            12.5,
            if primary { 600. } else { 500. },
            if primary { t.action_ink } else { t.ink },
        ))
}

fn toolbar(
    s: &State,
    d: &Doc,
    ar: &ArchiveState,
    t: &Theme,
    width: f32,
    show_inspector: bool,
) -> El {
    let ic = &s.icons;
    let doc_id = d.id;
    let mut bar = row()
        .key(format!("zip-toolbar-{doc_id}"))
        .w(width)
        .h(TOOLBAR_H)
        .px(12.)
        .gap(4.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line);

    if d.find_open {
        let match_count = ar.visible_rows.len();
        let match_label = if d.find_input.text.trim().is_empty() {
            String::new()
        } else if match_count == 1 {
            "1 match".into()
        } else {
            format!("{match_count} matches")
        };
        bar = bar.child(
            row()
                .grow(1.)
                .h(30.)
                .px(9.)
                .gap(7.)
                .center_y()
                .radius(6.)
                .fill(t.field)
                .border(1., t.accent)
                .child(t.icon(&ic.search, 14., t.soft))
                .child(
                    text_input(&d.find_input, ui::sans(13., 400.).lh(18.))
                        .key("find-input")
                        .single_line()
                        .label("Search archive")
                        .placeholder("Search (ext:rs, >1mb, is:dir)…", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(|s: &mut State| &mut s.doc_mut().unwrap().find_input)
                        .on_input_change(|s: &mut State, _| sync_search(s))
                        .on_submit(move |s: &mut State, tx: &mut Tx| {
                            let target = s.doc().and_then(|d| {
                                let ar = d.archive.as_ref()?;
                                ar.anchor.or_else(|| ar.visible_rows.first().copied())
                            });
                            if let Some(idx) = target {
                                activate_entry(s, doc_id, idx, tx);
                            }
                        }),
                )
                .child(if !match_label.is_empty() {
                    t.number(match_label, t.soft)
                } else {
                    el().size(0., 0.)
                })
                .child(
                    t.icon_btn("zip-find-close", "Close search (Esc)", &ic.x, false)
                        .size(22., 22.)
                        .radius(5.)
                        .on_press(close_search),
                ),
        );
    } else if ar.address_editing {
        bar = bar.child(
            row()
                .grow(1.)
                .h(30.)
                .px(9.)
                .gap(7.)
                .center_y()
                .radius(6.)
                .fill(t.field)
                .border(1., t.accent)
                .child(t.icon(&ic.folder, 14., t.soft))
                .child(
                    text_input(&ar.address_input, ui::sans(13., 400.).lh(18.))
                        .key("zip-address-input")
                        .single_line()
                        .label("Archive path")
                        .placeholder("Folder, file inside archive, or disk path…", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(|s: &mut State| {
                            &mut s.doc_mut().unwrap().archive.as_mut().unwrap().address_input
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| {
                            submit_address(s, doc_id, tx)
                        }),
                )
                .child(
                    t.icon_btn("zip-addr-copy", "Copy address", &ic.copy, false)
                        .size(22., 22.)
                        .radius(5.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            copy_address(s, doc_id, true, tx)
                        }),
                )
                .child(
                    t.icon_btn("zip-addr-close", "Cancel edit (Esc)", &ic.x, false)
                        .size(22., 22.)
                        .radius(5.)
                        .on_press(close_address),
                ),
        );
    } else {
        if !ar.nav_back.is_empty() {
            bar = bar.child(
                t.icon_btn("zip-back", "Back (Alt+←)", &ic.chevron_left, false)
                    .size(26., 28.)
                    .on_press(move |s: &mut State, tx: &mut Tx| go_back(s, doc_id, tx)),
            );
        }
        if !ar.nav_forward.is_empty() {
            bar = bar.child(
                t.icon_btn("zip-fwd", "Forward (Alt+→)", &ic.chevron_right, false)
                    .size(26., 28.)
                    .on_press(move |s: &mut State, tx: &mut Tx| go_forward(s, doc_id, tx)),
            );
        }
        if !ar.current_dir.is_empty() || ar.flat_mode {
            bar = bar.child(
                t.icon_btn("zip-up", "Parent folder (Backspace)", &ic.arrow_up, false)
                    .size(26., 28.)
                    .on_press(move |s: &mut State, tx: &mut Tx| go_up(s, doc_id, tx)),
            );
        }
        bar = bar.child(address_bar(d, ar, t));
    }

    let compact = width < COMPACT_BREAKPOINT;
    let wide = width >= MEDIUM_BREAKPOINT;
    let sel_count = ar.selected.len();
    let busy = ar.task.is_some();

    let mut right = row().center_y().gap(3.);
    if !d.find_open && !ar.address_editing {
        right = right.child(
            t.icon_btn("zip-search", "Search archive (Ctrl+F)", &ic.search, false)
                .size(28., 28.)
                .on_press(open_find),
        );
    }
    right = right
        .child(
            t.icon_btn(
                "zip-flat",
                if ar.flat_mode {
                    "Browse folders (L)"
                } else {
                    "Flat file list (L)"
                },
                &ic.list,
                ar.flat_mode,
            )
            .size(28., 28.)
            .on_press(move |s: &mut State, tx: &mut Tx| toggle_flat(s, doc_id, tx)),
        )
        .child(
            t.icon_btn(
                "zip-verify",
                if busy {
                    "Busy…"
                } else {
                    "Test archive integrity (T)"
                },
                &ic.shield_check,
                matches!(ar.verify_status, Some(VerifyStatus::Ok(..))),
            )
            .size(28., 28.)
            .on_press(move |s: &mut State, tx: &mut Tx| start_verify(s, doc_id, tx)),
        );
    if width >= 540. {
        right = right.child(
            t.icon_btn(
                "zip-inspector",
                "Toggle info pane (Space)",
                &ic.sidebar,
                show_inspector,
            )
            .size(28., 28.)
            .on_press(move |s: &mut State, tx: &mut Tx| toggle_inspector(s, doc_id, width, tx)),
        );
    }
    right = right.child(el().w(3.)).child(t.vdivider(18.)).child(el().w(3.));

    if compact {
        right = right.child(
            t.icon_btn("zip-add", "Add files to current folder", &ic.plus, false)
                .size(28., 28.)
                .on_press(move |s: &mut State, tx: &mut Tx| add_files_prompt(s, doc_id, tx)),
        );
    } else {
        right = right.child(
            ui_btn("zip-add", t, &ic.plus, "Add", false)
                .help("Add files to current folder")
                .help_delay(0.45)
                .on_press(move |s: &mut State, tx: &mut Tx| add_files_prompt(s, doc_id, tx)),
        );
    }

    if sel_count > 0 && !busy && wide {
        right = right.child(
            ui_btn(
                "zip-extract-sel",
                t,
                &ic.download,
                &format!("Extract ({sel_count})"),
                false,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let (sel, prefix) = s
                    .docs
                    .iter()
                    .find(|d| d.id == doc_id)
                    .map(|d| {
                        let sel: Vec<usize> = d
                            .archive
                            .as_ref()
                            .map(|ar| ar.selected.iter().copied().collect())
                            .unwrap_or_default();
                        (sel, current_extract_prefix(d))
                    })
                    .unwrap_or_default();
                extract_prompt(s, doc_id, sel, prefix, tx);
            }),
        );
    }

    right = right.child(
        ui_btn(
            "zip-extract-all",
            t,
            &ic.download,
            if busy {
                "Working…"
            } else if compact && sel_count > 0 {
                "Extract"
            } else if compact {
                "Extract"
            } else {
                "Extract all"
            },
            !busy,
        )
        .help("Extract entire archive (Ctrl+E)")
        .help_delay(0.45)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            extract_prompt(s, doc_id, vec![], String::new(), tx)
        }),
    );

    bar.child(right)
}

fn address_bar(d: &Doc, ar: &ArchiveState, t: &Theme) -> El {
    let doc_id = d.id;
    let root_name = d.source_name();
    let mut trail = row()
        .key("zip-address-bar")
        .grow(1.)
        .min_w(0.)
        .h(30.)
        .px(6.)
        .gap(2.)
        .center_y()
        .radius(6.)
        .fill(Color::TRANSPARENT)
        .hover(t.hover)
        .cursor(Cursor::Text)
        .help("Click to edit path or paste an address (Alt+D)")
        .help_delay(0.6)
        .clip_rounded(6.)
        .on_background_press(open_address)
        .on_secondary_press(move |s: &mut State, press, tx| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.context_menu = Some((ContextTarget::AddressBar, press.x, press.y));
            }
            tx.instant();
        });

    if ar.flat_mode {
        return trail
            .child(
                row()
                    .key("zip-crumb-root")
                    .role("button")
                    .focusable(true)
                    .label(format!("Go to root of {root_name}"))
                    .h(24.)
                    .px(5.)
                    .center_y()
                    .radius(4.)
                    .cursor(Cursor::Pointer)
                    .hover(t.active_bg)
                    .child(t.label(root_name, 13., 500., t.muted).truncate_middle())
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        navigate_dir(s, doc_id, String::new(), tx)
                    }),
            )
            .child(t.label("/", 12.5, 400., t.soft))
            .child(t.label("All files", 13., 500., t.ink).px(4.));
    }

    let at_root = ar.current_dir.is_empty();
    trail = trail.child(
        row()
            .key("zip-crumb-root")
            .role("button")
            .focusable(true)
            .label(format!("Go to root of {root_name}"))
            .h(24.)
            .px(5.)
            .center_y()
            .radius(4.)
            .cursor(Cursor::Pointer)
            .hover(t.active_bg)
            .child(
                t.label(
                    root_name,
                    13.,
                    if at_root { 500. } else { 400. },
                    if at_root { t.ink } else { t.muted },
                )
                .max_w(200.)
                .truncate_middle(),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| navigate_dir(s, doc_id, String::new(), tx)),
    );

    if !ar.current_dir.is_empty() {
        let segments: Vec<&str> = ar.current_dir.split('/').collect();
        let mut built = String::new();
        for (i, seg) in segments.iter().enumerate() {
            if !built.is_empty() {
                built.push('/');
            }
            built.push_str(seg);
            let target = built.clone();
            let last = i + 1 == segments.len();
            trail = trail
                .child(t.label("/", 12.5, 400., t.soft))
                .child(
                    row()
                        .key(format!("zip-crumb-{i}-{target}"))
                        .role("button")
                        .focusable(true)
                        .label(format!("Open folder {seg}"))
                        .h(24.)
                        .px(5.)
                        .center_y()
                        .radius(4.)
                        .cursor(Cursor::Pointer)
                        .hover(t.active_bg)
                        .child(
                            t.label(
                                *seg,
                                13.,
                                if last { 500. } else { 400. },
                                if last { t.ink } else { t.muted },
                            )
                            .max_w(160.)
                            .truncate_middle(),
                        )
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            navigate_dir(s, doc_id, target.clone(), tx)
                        }),
                );
        }
    }
    trail
}

fn col_widths(table_w: f32) -> (bool, bool, bool) {
    let show_modified = table_w >= 680.;
    let show_packed = table_w >= 540.;
    let show_ratio = table_w >= 440.;
    (show_packed, show_ratio, show_modified)
}

fn file_table(
    s: &State,
    d: &Doc,
    ar: &ArchiveState,
    t: &Theme,
    table_w: f32,
    body_h: f32,
    list_h: f32,
) -> El {
    let doc_id = d.id;
    let light = t.light;
    let (show_packed, show_ratio, show_modified) = col_widths(table_w);
    let show_path_hint = ar.flat_mode || !d.find_input.text.trim().is_empty();

    let header = table_header(s, doc_id, ar, t, table_w, show_packed, show_ratio, show_modified);

    let count = ar.visible_rows.len();
    let list_body = if count == 0 {
        let msg = if !d.find_input.text.trim().is_empty() {
            "No matching entries"
        } else {
            "Empty folder"
        };
        col()
            .key(format!("zip-empty-{doc_id}"))
            .size(table_w, list_h)
            .center()
            .gap(8.)
            .on_press(move |s: &mut State, tx: &mut Tx| clear_selection(s, doc_id, tx))
            .on_secondary_press(move |s: &mut State, press, tx| {
                if let Some(ar) = s
                    .docs
                    .iter_mut()
                    .find(|d| d.id == doc_id)
                    .and_then(|d| d.archive.as_mut())
                {
                    ar.context_menu = Some((ContextTarget::Background, press.x, press.y));
                }
                tx.instant();
            })
            .child(t.icon(&s.icons.folder, 20., t.soft))
            .child(t.label(msg, 13., 400., t.soft))
    } else {
        col()
            .key(format!("zip-scroll-{doc_id}-{}", ar.nav_gen))
            .size(table_w, list_h)
            .on_background_press(move |s: &mut State, tx: &mut Tx| clear_selection(s, doc_id, tx))
            .on_secondary_press(move |s: &mut State, press, tx| {
                if let Some(ar) = s
                    .docs
                    .iter_mut()
                    .find(|d| d.id == doc_id)
                    .and_then(|d| d.archive.as_mut())
                {
                    ar.context_menu = Some((ContextTarget::Background, press.x, press.y));
                }
                tx.instant();
            })
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_edge_fade(8.)
            .child(
                col()
                    .key(format!("zip-rows-{doc_id}-{}", ar.nav_gen))
                    .w(table_w)
                    .growth(rune::GrowthSpec::default())
                    .on_background_press(move |s: &mut State, tx: &mut Tx| {
                        clear_selection(s, doc_id, tx)
                    })
                    .virtual_rows(
                        count,
                        ROW_H,
                        move |s: &State, i| {
                            if let Some(entry_idx) = s
                                .docs
                                .iter()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_ref())
                                .and_then(|ar| ar.visible_rows.get(i))
                            {
                                format!("zip-row-{doc_id}-{entry_idx}").into()
                            } else {
                                format!("zip-row-{doc_id}-empty-{i}").into()
                            }
                        },
                        move |s: &State, i| {
                            let theme = Theme::new(light, table_w);
                            let Some(ar) = s
                                .docs
                                .iter()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_ref())
                            else {
                                return el();
                            };
                            let Some(&entry_idx) = ar.visible_rows.get(i) else {
                                return el();
                            };
                            let Some(entry) = ar.index.entries.get(entry_idx) else {
                                return el();
                            };
                            zip_row(
                                s,
                                doc_id,
                                ar,
                                entry_idx,
                                entry,
                                &theme,
                                table_w,
                                show_packed,
                                show_ratio,
                                show_modified,
                                show_path_hint,
                            )
                        },
                    ),
            )
    };

    col()
        .size(table_w, body_h)
        .fill(t.bg)
        .on_background_press(move |s: &mut State, tx: &mut Tx| clear_selection(s, doc_id, tx))
        .child(header)
        .child(list_body)
}

fn header_cell(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    t: &Theme,
    label: &'static str,
    col: SortCol,
    width: Option<f32>,
    align_right: bool,
) -> El {
    let active = ar.sort_col == col;
    let dir_label = if active {
        if ar.sort_asc {
            "ascending"
        } else {
            "descending"
        }
    } else {
        "unsorted"
    };
    let mut cell = row()
        .key(format!("zip-sort-{label}"))
        .role("button")
        .focusable(true)
        .label(format!("Sort by {label}, {dir_label}"))
        .h(HEADER_H)
        .px(6.)
        .gap(4.)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover(t.hover)
        .radius(4.);
    if let Some(w) = width {
        cell = cell.w(w);
    } else {
        cell = cell.grow(1.);
    }
    if align_right {
        cell = cell.child(el().grow(1.));
    }
    cell = cell.child(t.label(
        label,
        11.5,
        if active { 500. } else { 400. },
        if active { t.muted } else { t.soft },
    ));
    if active {
        cell = cell.child(t.icon(
            if ar.sort_asc {
                &s.icons.chevron_up
            } else {
                &s.icons.chevron_down
            },
            11.,
            t.muted,
        ));
    }
    cell.on_press(move |s: &mut State, tx: &mut Tx| set_sort(s, doc_id, col, tx))
}

fn table_header(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    t: &Theme,
    table_w: f32,
    show_packed: bool,
    show_ratio: bool,
    show_modified: bool,
) -> El {
    let mut hdr = row()
        .w(table_w)
        .h(HEADER_H)
        .px(12.)
        .gap(4.)
        .center_y()
        .fill(t.bg)
        .border_sides([0., 0., 1., 0.], t.line)
        .child(header_cell(s, doc_id, ar, t, "Name", SortCol::Name, None, false))
        .child(header_cell(
            s,
            doc_id,
            ar,
            t,
            "Size",
            SortCol::Size,
            Some(82.),
            true,
        ));
    if show_packed {
        hdr = hdr.child(header_cell(
            s,
            doc_id,
            ar,
            t,
            "Packed",
            SortCol::Packed,
            Some(82.),
            true,
        ));
    }
    if show_ratio {
        hdr = hdr.child(header_cell(
            s,
            doc_id,
            ar,
            t,
            "Saved",
            SortCol::Ratio,
            Some(66.),
            true,
        ));
    }
    if show_modified {
        hdr = hdr.child(header_cell(
            s,
            doc_id,
            ar,
            t,
            "Modified",
            SortCol::Modified,
            Some(124.),
            true,
        ));
    }
    hdr
}

#[allow(clippy::too_many_arguments)]
fn zip_row(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    entry_idx: usize,
    entry: &ArchiveEntry,
    t: &Theme,
    table_w: f32,
    show_packed: bool,
    show_ratio: bool,
    show_modified: bool,
    show_path_hint: bool,
) -> El {
    let selected = ar.selected.contains(&entry_idx);
    let (icon_px, icon_color) = entry_icon(&s.icons, entry, t, selected);

    let (size_text, packed_text, ratio_text, ratio_color) = if entry.is_dir {
        let st = ar.index.stats(&entry.path);
        let pct = archive::savings_pct(st.uncompressed, st.compressed);
        let (rt, rc) = match pct {
            Some(p) if p > 0 => (format!("−{p}%"), t.good),
            Some(0) => ("—".into(), t.soft),
            Some(p) => (format!("+{}%", -p), t.bad),
            None => ("—".into(), t.soft),
        };
        (
            engine::format_bytes(st.uncompressed),
            engine::format_bytes(st.compressed),
            rt,
            rc,
        )
    } else {
        let (rt, rc) = match entry.savings_pct() {
            Some(p) if p > 0 => (format!("−{p}%"), t.good),
            Some(0) => ("—".into(), t.soft),
            Some(p) => (format!("+{}%", -p), t.bad),
            None => ("—".into(), t.soft),
        };
        (
            engine::format_bytes(entry.uncompressed_size),
            engine::format_bytes(entry.compressed_size),
            rt,
            rc,
        )
    };

    let mut name_col = row().grow(1.).min_w(0.).center_y().gap(8.);
    name_col = name_col.child(t.icon(icon_px, 15., icon_color));
    if show_path_hint && !entry.parent.is_empty() {
        name_col = name_col.child(
            row()
                .grow(1.)
                .min_w(0.)
                .center_y()
                .gap(6.)
                .child(
                    t.label(
                        &entry.name,
                        13.,
                        if entry.is_dir { 500. } else { 400. },
                        if selected { t.active_ink } else { t.ink },
                    )
                    .truncate_middle(),
                )
                .child(
                    t.label(&entry.parent, 12., 400., t.soft)
                        .max_w(160.)
                        .truncate_middle(),
                ),
        );
    } else {
        name_col = name_col.child(
            t.label(
                &entry.name,
                13.,
                if entry.is_dir { 500. } else { 400. },
                if selected { t.active_ink } else { t.ink },
            )
            .grow(1.)
            .truncate_middle(),
        );
    }
    if entry.encrypted {
        name_col = name_col.child(
            t.icon(&s.icons.lock, 12., t.soft)
                .help("Password-protected"),
        );
    }

    let mut item = row()
        .role("button")
        .focusable(true)
        .checked(selected)
        .label(entry.name.clone())
        .help(entry.path.clone())
        .help_delay(0.75)
        .w(table_w)
        .h(ROW_H)
        .px(12.)
        .gap(4.)
        .center_y()
        .cursor(Cursor::Pointer)
        .fill(if selected {
            t.active_bg
        } else {
            Color::TRANSPARENT
        })
        .hover(if selected { t.active_bg } else { t.hover })
        .press(t.active_bg);

    if selected {
        item = item.child(
            el().absolute(0., 5.)
                .size(2., ROW_H - 10.)
                .radius(1.)
                .fill(t.accent),
        );
    }

    let (exact_raw, exact_packed, method_tip) = if entry.is_dir {
        let st = ar.index.stats(&entry.path);
        (
            format_exact_bytes(st.uncompressed),
            format_exact_bytes(st.compressed),
            format!("{} files", st.file_count),
        )
    } else {
        (
            format_exact_bytes(entry.uncompressed_size),
            format_exact_bytes(entry.compressed_size),
            entry.method.clone(),
        )
    };
    item = item.child(name_col).child(
        row()
            .w(82.)
            .px(6.)
            .help(exact_raw)
            .help_delay(0.5)
            .child(el().grow(1.))
            .child(t.label(size_text, 12.5, 400., if selected { t.ink } else { t.muted })),
    );
    if show_packed {
        item = item.child(
            row()
                .w(82.)
                .px(6.)
                .help(exact_packed)
                .help_delay(0.5)
                .child(el().grow(1.))
                .child(t.label(packed_text, 12.5, 400., t.soft)),
        );
    }
    if show_ratio {
        item = item.child(
            row()
                .w(66.)
                .px(6.)
                .help(method_tip)
                .help_delay(0.5)
                .child(el().grow(1.))
                .child(t.label(ratio_text, 12.5, 400., ratio_color)),
        );
    }
    if show_modified {
        item = item.child(
            row().w(124.).px(6.).child(el().grow(1.)).child(
                t.label(
                    if entry.modified_label.is_empty() {
                        "—".into()
                    } else {
                        entry.modified_label.clone()
                    },
                    12.,
                    400.,
                    t.soft,
                ),
            ),
        );
    }

    item.on_press_with(rune::Mods::SHIFT, move |s: &mut State, tx: &mut Tx| {
        select_entry(s, doc_id, entry_idx, false, true, tx)
    })
    .on_press_with(rune::Mods::CTRL, move |s: &mut State, tx: &mut Tx| {
        select_entry(s, doc_id, entry_idx, true, false, tx)
    })
    .on_press_with(rune::Mods::CMD, move |s: &mut State, tx: &mut Tx| {
        select_entry(s, doc_id, entry_idx, true, false, tx)
    })
    .on_press(move |s: &mut State, tx: &mut Tx| {
        select_entry(s, doc_id, entry_idx, false, false, tx)
    })
    .on_secondary_press(move |s: &mut State, press, tx| {
        if let Some(ar) = s
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.archive.as_mut())
        {
            if !ar.selected.contains(&entry_idx) {
                ar.selected.clear();
                ar.selected.insert(entry_idx);
                ar.anchor = Some(entry_idx);
            }
            ar.context_menu = Some((ContextTarget::Entry(entry_idx), press.x, press.y));
        }
        ensure_preview(s, doc_id, entry_idx);
        tx.instant();
    })
    .on_double_press(move |s: &mut State, tx: &mut Tx| activate_entry(s, doc_id, entry_idx, tx))
}

fn inspector_pane(
    s: &State,
    d: &Doc,
    ar: &ArchiveState,
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let (inner_key, inner) = if ar.selected.len() >= 2 {
        (
            format!("zip-ins-multi-{}", ar.selected.len()),
            multi_inspector(s, d.id, ar, t, width - 28.),
        )
    } else if let Some(entry_idx) = ar.preview_entry
        && let Some(entry) = ar.index.entries.get(entry_idx)
    {
        if entry.is_dir {
            (
                format!("zip-ins-dir-{entry_idx}"),
                folder_inspector(s, d.id, ar, entry_idx, entry, t, width - 28.),
            )
        } else {
            (
                format!("zip-ins-file-{entry_idx}"),
                file_inspector(s, d.id, ar, entry_idx, entry, t, width - 28., height - 28.),
            )
        }
    } else {
        (
            "zip-ins-overview".to_owned(),
            archive_overview(s, d, ar, t, width - 28.),
        )
    };

    col()
        .key(format!("zip-inspector-{}", d.id))
        .size(width, height)
        .fill(t.stage)
        .border_sides([0., 0., 0., 1.], t.line)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(8.)
        .child(
            col()
                .key(inner_key)
                .w(width)
                .px(14.)
                .py(14.)
                .gap(10.)
                .child(inner),
        )
}

fn ratio_bar(fraction: f32, bar_color: Color, t: &Theme, width: f32) -> El {
    let f = fraction.clamp(0., 1.);
    row()
        .w(width)
        .h(3.)
        .radius(1.5)
        .fill(t.line)
        .clip_rounded(1.5)
        .child(el().w((width * f).max(if f > 0. { 2. } else { 0. })).h(3.).fill(bar_color))
}

fn meta_row(t: &Theme, label: &str, value: impl Into<String>, value_color: Color, mono: bool) -> El {
    row()
        .w_full()
        .h(18.)
        .center_y()
        .gap(8.)
        .child(t.label(label, 12., 400., t.soft))
        .child(el().grow(1.))
        .child(if mono {
            t.mono(value, 11.5, 400., value_color).truncate_middle()
        } else {
            t.label(value, 12., 400., value_color).truncate_middle()
        })
}

fn inspector_btn(
    key: impl Into<String>,
    t: &Theme,
    icon: &Pixels,
    label: &str,
    primary: bool,
    danger: bool,
) -> El {
    let fg = if danger { t.bad } else { t.ink };
    let icon_fg = if danger {
        t.bad
    } else if primary {
        t.ink
    } else {
        t.muted
    };
    row()
        .key(key.into())
        .role("button")
        .focusable(true)
        .label(label.to_string())
        .cursor(Cursor::Pointer)
        .w_full()
        .h(30.)
        .px(10.)
        .gap(7.)
        .center_y()
        .radius(7.)
        .fill(if primary { t.active_bg } else { t.field })
        .border(1., if primary { t.soft } else { t.edge })
        .hover(if primary { t.active_bg } else { t.hover })
        .press(t.line)
        .press_scale(0.985)
        .press_motion(ui::ease(0.08), ui::ease(0.14))
        .child(t.icon(icon, 13.5, icon_fg))
        .child(t.label(label, 12.5, if primary { 600. } else { 500. }, fg).truncate_middle())
}

fn archive_overview(s: &State, d: &Doc, ar: &ArchiveState, t: &Theme, w: f32) -> El {
    let idx = &ar.index;
    let doc_id = d.id;
    let saved = idx.overall_savings_pct();
    let method_summary = idx
        .methods
        .iter()
        .take(3)
        .map(|(m, _)| m.as_str())
        .collect::<Vec<_>>()
        .join(", ");

    let mut panel = col()
        .w(w)
        .gap(12.)
        .child(
            row()
                .key("ov-head")
                .w(w)
                .gap(8.)
                .center_y()
                .child(t.icon(&s.icons.archive, 16., t.muted))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(1.)
                        .child(
                            t.label(d.source_name(), 13.5, 600., t.ink)
                                .truncate_middle(),
                        )
                        .child(t.label("ZIP archive", 11.5, 400., t.soft)),
                ),
        )
        .child(el().key("ov-top-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("ov-meta")
                .w(w)
                .gap(4.)
                .child(meta_row(t, "Files", idx.total_files.to_string(), t.ink, false))
                .child(meta_row(t, "Folders", idx.total_dirs.to_string(), t.ink, false))
                .child(meta_row(
                    t,
                    "Size",
                    engine::format_bytes(idx.total_uncompressed),
                    t.ink,
                    false,
                ))
                .child(meta_row(
                    t,
                    "Packed",
                    engine::format_bytes(idx.total_compressed),
                    t.muted,
                    false,
                ))
                .child(meta_row(
                    t,
                    "On disk",
                    engine::format_bytes(idx.file_size),
                    t.muted,
                    false,
                ))
                .child(meta_row(
                    t,
                    "Saved",
                    match saved {
                        Some(p) if p > 0 => format!("−{p}%"),
                        Some(0) => "0%".into(),
                        Some(p) => format!("+{}%", -p),
                        None => "—".into(),
                    },
                    if saved.is_some_and(|p| p > 0) {
                        t.good
                    } else {
                        t.soft
                    },
                    false,
                ))
                .child(if !method_summary.is_empty() {
                    meta_row(t, "Method", method_summary, t.muted, false)
                } else {
                    el().size(0., 0.)
                })
                .child(if idx.encrypted_count > 0 {
                    meta_row(t, "Encrypted", idx.encrypted_count.to_string(), t.muted, false)
                } else {
                    el().size(0., 0.)
                }),
        );

    if let Some(status) = &ar.verify_status {
        let (msg, detail, c) = match status {
            VerifyStatus::Ok(n, 0) => (format!("Verified · {n} files OK"), None, t.good),
            VerifyStatus::Ok(n, enc) => (
                format!("Verified · {n} OK, {enc} encrypted"),
                None,
                t.good,
            ),
            VerifyStatus::Failed(n, reason) => (
                format!("{n} corrupt entries"),
                Some(reason.as_str()),
                t.bad,
            ),
        };
        let mut line = col().key("ov-verify-badge").w(w).gap(3.).child(
            row()
                .w_full()
                .gap(6.)
                .center_y()
                .child(t.icon(&s.icons.shield_check, 13., c))
                .child(t.label(msg, 12., 500., c).grow(1.).truncate_middle()),
        );
        if let Some(reason) = detail {
            line = line.child(t.label(reason, 11.5, 400., t.muted).wrap());
        }
        panel = panel.child(line);
    }

    if !idx.comment.is_empty() {
        panel = panel.child(
            col()
                .key("ov-comment")
                .w(w)
                .gap(4.)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(t.label("Comment", 11.5, 500., t.soft))
                        .child(el().grow(1.))
                        .child(
                            t.ghost_icon_label("ov-edit-comment", "Edit", &s.icons.pen, false)
                                .h(20.)
                                .px(6.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    open_comment_dialog(s, doc_id, tx)
                                }),
                        ),
                )
                .child(t.label(&idx.comment, 12., 400., t.muted).wrap()),
        );
    }

    panel
        .child(el().key("ov-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("ov-actions")
                .w(w)
                .gap(6.)
                .child(
                    inspector_btn("ov-extract", t, &s.icons.download, "Extract all…", true, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            extract_prompt(s, doc_id, vec![], String::new(), tx)
                        }),
                )
                .child(
                    row()
                        .w(w)
                        .gap(6.)
                        .child(
                            inspector_btn("ov-add", t, &s.icons.plus, "Add files…", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    add_files_prompt(s, doc_id, tx)
                                }),
                        )
                        .child(
                            inspector_btn(
                                "ov-verify",
                                t,
                                &s.icons.shield_check,
                                "Verify",
                                false,
                                false,
                            )
                            .grow(1.)
                            .on_press(move |s: &mut State, tx: &mut Tx| start_verify(s, doc_id, tx)),
                        ),
                )
                .child(
                    row()
                        .w(w)
                        .gap(6.)
                        .child(
                            inspector_btn("ov-add-dir", t, &s.icons.folder, "Add folder", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    let dir = s
                                        .docs
                                        .iter()
                                        .find(|d| d.id == doc_id)
                                        .and_then(|d| d.archive.as_ref())
                                        .map(|ar| ar.current_dir.clone())
                                        .unwrap_or_default();
                                    add_folder_prompt_into(s, doc_id, dir, tx);
                                }),
                        )
                        .child(
                            inspector_btn("ov-new-dir", t, &s.icons.folder_plus, "New folder", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    open_new_folder(s, tx)
                                }),
                        ),
                )
                .child(if idx.comment.is_empty() {
                    row()
                        .w(w)
                        .gap(6.)
                        .child(
                            inspector_btn("ov-comment-btn", t, &s.icons.pen, "Comment", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    open_comment_dialog(s, doc_id, tx)
                                }),
                        )
                        .child(
                            inspector_btn("ov-copy", t, &s.icons.copy, "Copy path", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    copy_address(s, doc_id, true, tx)
                                }),
                        )
                } else {
                    inspector_btn("ov-copy", t, &s.icons.copy, "Copy archive path", false, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            copy_address(s, doc_id, true, tx)
                        })
                }),
        )
}

fn folder_inspector(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    entry_idx: usize,
    entry: &ArchiveEntry,
    t: &Theme,
    w: f32,
) -> El {
    let st = ar.index.stats(&entry.path);
    let saved = archive::savings_pct(st.uncompressed, st.compressed);
    let parent_prefix = entry.parent.clone();

    let mut panel = col()
        .w(w)
        .gap(12.)
        .child(
            row()
                .key("fld-head")
                .w(w)
                .gap(8.)
                .center_y()
                .child(t.icon(&s.icons.folder, 16., t.muted))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(1.)
                        .child(t.label(&entry.name, 13.5, 600., t.ink).truncate_middle())
                        .child(t.label(&entry.path, 11.5, 400., t.soft).truncate_middle()),
                ),
        )
        .child(el().key("fld-top-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("fld-meta")
                .w(w)
                .gap(4.)
                .child(meta_row(t, "Files", st.file_count.to_string(), t.ink, false))
                .child(meta_row(t, "Subfolders", st.dir_count.to_string(), t.ink, false))
                .child(meta_row(
                    t,
                    "Size",
                    engine::format_bytes(st.uncompressed),
                    t.ink,
                    false,
                ))
                .child(meta_row(
                    t,
                    "Packed",
                    engine::format_bytes(st.compressed),
                    t.muted,
                    false,
                ))
                .child(meta_row(
                    t,
                    "Saved",
                    match saved {
                        Some(p) if p > 0 => format!("−{p}%"),
                        Some(0) => "0%".into(),
                        Some(p) => format!("+{}%", -p),
                        None => "—".into(),
                    },
                    if saved.is_some_and(|p| p > 0) {
                        t.good
                    } else {
                        t.soft
                    },
                    false,
                )),
        );

    if !st.categories.is_empty() && st.uncompressed > 0 {
        let mut breakdown = col()
            .key("fld-cats")
            .w(w)
            .gap(4.)
            .child(t.label("Contents", 11.5, 500., t.soft));
        for &(cat, count, bytes) in st.categories.iter().take(5) {
            breakdown = breakdown.child(meta_row(
                t,
                &format!("{cat} ({count})"),
                engine::format_bytes(bytes),
                t.muted,
                false,
            ));
        }
        panel = panel
            .child(el().key("fld-cat-div").w(w).h(1.).fill(t.line))
            .child(breakdown);
    }

    let path_for_nav = entry.path.clone();
    panel
        .child(el().key("fld-act-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("fld-actions")
                .w(w)
                .gap(6.)
                .child(
                    inspector_btn("fld-open", t, &s.icons.folder, "Open folder", true, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            navigate_dir(s, doc_id, path_for_nav.clone(), tx)
                        }),
                )
                .child(
                    inspector_btn(
                        "fld-extract",
                        t,
                        &s.icons.download,
                        "Extract folder…",
                        false,
                        false,
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        extract_prompt(s, doc_id, vec![entry_idx], parent_prefix.clone(), tx)
                    }),
                )
                .child(
                    row()
                        .w(w)
                        .gap(6.)
                        .child(
                            inspector_btn("fld-copy", t, &s.icons.copy, "Copy path", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    copy_entry_path(s, doc_id, entry_idx, tx)
                                }),
                        )
                        .child(
                            inspector_btn("fld-ren", t, &s.icons.pen, "Rename", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    open_rename(s, doc_id, entry_idx, tx)
                                }),
                        ),
                )
                .child(
                    inspector_btn("fld-del", t, &s.icons.trash, "Delete folder…", false, true)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            confirm_delete_selected(s, doc_id, tx)
                        }),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn file_inspector(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    entry_idx: usize,
    entry: &ArchiveEntry,
    t: &Theme,
    w: f32,
    avail_h: f32,
) -> El {
    let (icon_px, _) = entry_icon(&s.icons, entry, t, false);
    let can_open = entry.kind_hint().is_some() && !entry.encrypted;
    let saved = entry.savings_pct();
    let preview_h = (avail_h * 0.34).clamp(116., 196.);

    let header = row()
        .key("file-head")
        .w(w)
        .gap(8.)
        .center_y()
        .child(t.icon(icon_px, 16., t.muted))
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(1.)
                .child(t.label(&entry.name, 13.5, 600., t.ink).truncate_middle())
                .child(
                    t.label(
                        if entry.parent.is_empty() {
                            "Archive root"
                        } else {
                            entry.parent.as_str()
                        },
                        11.5,
                        400.,
                        t.soft,
                    )
                    .truncate_middle(),
                ),
        );

    let preview_stage = match ar.preview_cache.get(&entry_idx) {
        None => col()
            .key("file-prev-load")
            .w(w)
            .h(92.)
            .center()
            .radius(6.)
            .fill(t.field)
            .child(t.label("Loading preview…", 12., 400., t.soft)),
        Some(CachedPreview::Image { px, width, height }) => col()
            .key("file-prev-img")
            .w(w)
            .gap(5.)
            .child(
                el().w(w)
                    .h(preview_h)
                    .px(8.)
                    .py(8.)
                    .radius(6.)
                    .fill(t.field)
                    .center()
                    .child(el().w(w - 16.).h(preview_h - 16.).pixels_fit(px, SurfaceFit::Fit)),
            )
            .child(meta_row(
                t,
                "Dimensions",
                format!("{width} × {height} px"),
                t.muted,
                false,
            )),
        Some(CachedPreview::Svg {
            px,
            dims,
            excerpt,
            spans_dark,
            spans_light,
            truncated,
            render_error,
        }) => {
            let show_code = ar.svg_show_code;
            let backdrop = ar.svg_backdrop;
            let (svg_zoom, svg_pan) = if ar.svg_preview_entry == Some(entry_idx) {
                (ar.svg_zoom, ar.svg_pan)
            } else {
                (1.0, [0., 0.])
            };
            let toggle_row = row()
                .key("zip-svg-toggle-row")
                .w(w)
                .center_y()
                .gap(4.)
                .child(
                    row()
                        .key("zip-svg-modes")
                        .h(26.)
                        .px(2.)
                        .gap(2.)
                        .center_y()
                        .radius(6.)
                        .fill(t.field)
                        .child(
                            crate::svg_preview::mode_btn("zip-svg-preview", "Preview", !show_code, t)
                                .h(22.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    if let Some(ar) = s
                                        .docs
                                        .iter_mut()
                                        .find(|d| d.id == doc_id)
                                        .and_then(|d| d.archive.as_mut())
                                    {
                                        ar.svg_show_code = false;
                                        tx.instant();
                                    }
                                }),
                        )
                        .child(
                            crate::svg_preview::mode_btn("zip-svg-code", "Code", show_code, t)
                                .h(22.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    if let Some(ar) = s
                                        .docs
                                        .iter_mut()
                                        .find(|d| d.id == doc_id)
                                        .and_then(|d| d.archive.as_mut())
                                    {
                                        ar.svg_show_code = true;
                                        tx.instant();
                                    }
                                }),
                        ),
                )
                .child(el().key("zip-svg-spacer").grow(1.))
                .child(if !show_code {
                    t.ghost_icon_label("zip-svg-bg", backdrop.label(), &s.icons.image, false)
                        .h(24.)
                        .px(6.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                ar.svg_backdrop = ar.svg_backdrop.next();
                                tx.instant();
                            }
                        })
                } else {
                    el().key("zip-svg-bg-empty").size(0., 0.)
                });

            let body = if show_code {
                let spans = if t.light { spans_light } else { spans_dark };
                let code_style = rune::TextStyle::new(11., 400.)
                    .family(rune::Family::Named("IBM Plex Mono"))
                    .lh(15.5);
                let txt_el = if spans.is_empty() {
                    rune::text(excerpt.clone())
                        .font(code_style)
                        .color(t.muted)
                        .selectable(true)
                } else {
                    rune::text(excerpt.clone())
                        .font(code_style)
                        .color(t.ink)
                        .spans(spans.clone())
                        .selectable(true)
                };
                let mut code_box = col().w(w).gap(3.).child(
                    col()
                        .w(w)
                        .h(preview_h)
                        .radius(6.)
                        .clip_rounded(6.)
                        .fill(t.field)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(col().w(w).px(10.).py(8.).clip_rounded(6.).child(txt_el)),
                );
                if *truncated {
                    code_box = code_box.child(t.label("Truncated preview", 11., 400., t.soft));
                }
                code_box
            } else {
                let mut surf = crate::svg_preview::preview_surface(
                    format!("zip-svg-surf-{entry_idx}"),
                    px.as_ref(),
                    backdrop,
                    t,
                    w,
                    preview_h,
                    svg_zoom,
                    svg_pan,
                    16.,
                )
                .radius(6.)
                .clip_rounded(6.);
                if let Some((_, rw, rh)) = px.as_ref() {
                    let vp = crate::svg_preview::SvgViewport {
                        w,
                        h: preview_h,
                        rw: *rw,
                        rh: *rh,
                        pad: 16.,
                    };
                    surf = surf
                        .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
                            if drag.phase == rune::Phase::Up || drag.cancelled() {
                                tx.set_cursor(None);
                            }
                            let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            else {
                                return;
                            };
                            if ar.svg_preview_entry != Some(entry_idx) {
                                ar.svg_preview_entry = Some(entry_idx);
                                ar.svg_zoom = 1.0;
                                ar.svg_pan = [0., 0.];
                            }
                            if drag.phase == rune::Phase::Down {
                                if drag.clicks == 2 {
                                    vp.inspect_at(
                                        &mut ar.svg_zoom,
                                        &mut ar.svg_pan,
                                        drag.x,
                                        drag.y,
                                    );
                                }
                                drag.data_xy = ar.svg_pan;
                                drag.data_rect = [0., 0., 0., 0.];
                                if vp.can_pan(ar.svg_zoom) {
                                    tx.set_cursor(Some(Cursor::Grabbing));
                                }
                            } else if drag.cancelled() {
                                ar.svg_pan = drag.data_xy;
                            } else {
                                let [prev_dx, prev_dy, ..] = drag.data_rect;
                                let speed = if drag.press_mods().shift { 0.25 } else { 1. };
                                vp.pan_by(
                                    ar.svg_zoom,
                                    &mut ar.svg_pan,
                                    (drag.dx - prev_dx) * speed,
                                    (drag.dy - prev_dy) * speed,
                                );
                                drag.data_rect = [drag.dx, drag.dy, 0., 0.];
                            }
                            tx.instant();
                        })
                        .on_wheel(move |s: &mut State, e: rune::WheelEvent, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                if ar.svg_preview_entry != Some(entry_idx) {
                                    ar.svg_preview_entry = Some(entry_idx);
                                    ar.svg_zoom = 1.0;
                                    ar.svg_pan = [0., 0.];
                                }
                                if (e.precise || e.touch) && !e.notch && !e.mods.cmd && !e.mods.ctrl
                                {
                                    vp.pan_by(ar.svg_zoom, &mut ar.svg_pan, e.dx, e.dy);
                                } else {
                                    let delta =
                                        e.ticks.map_or(e.dy / 220., |ticks| ticks * 1.25_f32.ln());
                                    let factor = delta.clamp(-0.7, 0.7).exp();
                                    let target = ar.svg_zoom * factor;
                                    vp.zoom_at(
                                        &mut ar.svg_zoom,
                                        &mut ar.svg_pan,
                                        target,
                                        e.x,
                                        e.y,
                                    );
                                }
                            }
                            tx.instant();
                            true
                        });
                }
                let mut view = col().w(w).gap(4.).child(surf);
                if let Some(err) = render_error {
                    view = view.child(t.label(format!("Render error: {err}"), 11., 400., t.bad).wrap());
                } else if let Some(d_str) = dims {
                    view = view.child(meta_row(t, "ViewBox", d_str, t.muted, false));
                }
                view
            };

            col().key("file-prev-svg").w(w).gap(6.).child(toggle_row).child(body)
        }
        Some(CachedPreview::Text {
            excerpt,
            spans_dark,
            spans_light,
            truncated,
        }) => {
            let spans = if t.light { spans_light } else { spans_dark };
            let code_style = rune::TextStyle::new(11., 400.)
                .family(rune::Family::Named("IBM Plex Mono"))
                .lh(15.5);
            let txt_el = if spans.is_empty() {
                rune::text(excerpt.clone())
                    .font(code_style)
                    .color(t.muted)
                    .selectable(true)
            } else {
                rune::text(excerpt.clone())
                    .font(code_style)
                    .color(t.ink)
                    .spans(spans.clone())
                    .selectable(true)
            };
            let mut box_col = col().key("file-prev-txt").w(w).gap(3.).child(
                col()
                    .w(w)
                    .h(preview_h)
                    .radius(6.)
                    .clip_rounded(6.)
                    .fill(t.field)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        col()
                            .w(w)
                            .px(10.)
                            .py(8.)
                            .clip_rounded(6.)
                            .child(txt_el),
                    ),
            );
            if *truncated {
                box_col = box_col.child(t.label("Truncated preview", 11., 400., t.soft));
            }
            box_col
        }
        Some(CachedPreview::Encrypted) => col()
            .key("file-prev-enc")
            .w(w)
            .h(88.)
            .center()
            .gap(6.)
            .radius(6.)
            .fill(t.field)
            .child(t.icon(&s.icons.lock, 18., t.soft))
            .child(t.label("Password-protected", 12., 400., t.muted)),
        Some(CachedPreview::TooLarge { bytes }) => col()
            .key("file-prev-big")
            .w(w)
            .h(88.)
            .center()
            .gap(4.)
            .radius(6.)
            .fill(t.field)
            .child(t.label("Too large to preview", 12., 400., t.muted))
            .child(t.label(engine::format_bytes(*bytes), 11.5, 400., t.soft)),
        Some(CachedPreview::Binary { kind_label, bytes }) => col()
            .key("file-prev-bin")
            .w(w)
            .h(88.)
            .center()
            .gap(5.)
            .radius(6.)
            .fill(t.field)
            .child(t.icon(icon_px, 20., t.soft))
            .child(t.label(*kind_label, 12., 400., t.muted))
            .child(t.label(engine::format_bytes(*bytes), 11.5, 400., t.soft)),
        Some(CachedPreview::Unsupported { reason }) => col()
            .key("file-prev-unsup")
            .w(w)
            .h(80.)
            .center()
            .radius(6.)
            .fill(t.field)
            .child(t.label(reason, 12., 400., t.soft).wrap()),
    };

    let mut meta = col()
        .key("file-meta")
        .w(w)
        .gap(3.)
        .child(meta_row(
            t,
            "Size",
            engine::format_bytes(entry.uncompressed_size),
            t.ink,
            false,
        ))
        .child(meta_row(
            t,
            "Packed",
            engine::format_bytes(entry.compressed_size),
            t.muted,
            false,
        ))
        .child(meta_row(
            t,
            "Saved",
            match saved {
                Some(p) if p > 0 => format!("−{p}%"),
                Some(0) => "0%".into(),
                Some(p) => format!("+{}%", -p),
                None if entry.method == "Stored" => "Stored".into(),
                None => "—".into(),
            },
            if saved.is_some_and(|p| p > 0) {
                t.good
            } else {
                t.soft
            },
            false,
        ))
        .child(meta_row(t, "Method", &entry.method, t.muted, false))
        .child(if !entry.modified_label.is_empty() {
            meta_row(t, "Modified", &entry.modified_label, t.muted, false)
        } else {
            el().size(0., 0.)
        })
        .child(
            row()
                .key("meta-crc-copy")
                .role("button")
                .cursor(Cursor::Pointer)
                .help("Click to copy CRC-32")
                .help_delay(0.4)
                .radius(4.)
                .hover(t.hover)
                .on_press(move |s: &mut State, tx: &mut Tx| copy_entry_crc(s, doc_id, entry_idx, tx))
                .child(meta_row(
                    t,
                    "CRC-32",
                    format!("{:08x}", entry.crc32),
                    t.muted,
                    true,
                )),
        );
    if let Some(mode) = entry.unix_mode {
        meta = meta.child(meta_row(
            t,
            "Permissions",
            archive::format_unix_mode(mode),
            t.muted,
            true,
        ));
    }
    if !entry.comment.is_empty() {
        meta = meta.child(
            col()
                .w(w)
                .pt(3.)
                .gap(2.)
                .child(t.label("Comment", 11.5, 500., t.soft))
                .child(t.label(&entry.comment, 12., 400., t.muted).wrap()),
        );
    }

    let parent_prefix = entry.parent.clone();
    let is_text = !entry.encrypted
        && (matches!(
            ar.preview_cache.get(&entry_idx),
            Some(CachedPreview::Text { .. } | CachedPreview::Svg { .. })
        ) || archive::looks_like_text(&entry.name));

    let mut actions = col().key("file-actions").w(w).gap(6.);
    // Compact 2-column action layout keeps EVERY button above the fold at 720px height.
    if can_open {
        actions = actions.child(
            row()
                .w(w)
                .gap(6.)
                .child(
                    inspector_btn("zip-open-tab", t, &s.icons.file_text, "Open in tab", true, false)
                        .grow(1.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            activate_entry(s, doc_id, entry_idx, tx)
                        }),
                )
                .child(
                    inspector_btn("zip-extract-one", t, &s.icons.download, "Extract…", false, false)
                        .grow(1.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            extract_prompt(s, doc_id, vec![entry_idx], parent_prefix.clone(), tx)
                        }),
                ),
        );
    } else {
        actions = actions.child(
            inspector_btn("zip-extract-one", t, &s.icons.download, "Extract file…", true, false)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    extract_prompt(s, doc_id, vec![entry_idx], parent_prefix.clone(), tx)
                }),
        );
    }
    let mut copy_row = row().w(w).gap(6.);
    if is_text {
        copy_row = copy_row.child(
            inspector_btn("zip-copy-text", t, &s.icons.copy, "Copy text", false, false)
                .grow(1.)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    copy_entry_text(s, doc_id, entry_idx, tx)
                }),
        );
    }
    copy_row = copy_row.child(
        inspector_btn("zip-copy-path", t, &s.icons.copy, "Copy path", false, false)
            .grow(1.)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                copy_entry_path(s, doc_id, entry_idx, tx)
            }),
    );
    actions = actions.child(copy_row).child(
        row()
            .w(w)
            .gap(6.)
            .child(
                inspector_btn("zip-ren-one", t, &s.icons.pen, "Rename…", false, false)
                    .grow(1.)
                    .on_press(move |s: &mut State, tx: &mut Tx| open_rename(s, doc_id, entry_idx, tx)),
            )
            .child(
                inspector_btn("zip-del-one", t, &s.icons.trash, "Delete…", false, true)
                    .grow(1.)
                    .on_press(move |s: &mut State, tx: &mut Tx| confirm_delete_selected(s, doc_id, tx)),
            ),
    );

    col()
        .w(w)
        .gap(10.)
        .child(header)
        .child(preview_stage)
        .child(meta)
        .child(el().key("file-act-div").w(w).h(1.).fill(t.line))
        .child(actions)
}

fn status_bar(s: &State, d: &Doc, ar: &ArchiveState, t: &Theme, width: f32) -> El {
    let doc_id = d.id;
    let bar = row()
        .key(format!("zip-status-{doc_id}"))
        .w(width)
        .h(STATUS_H)
        .px(12.)
        .gap(8.)
        .center_y()
        .fill(t.bg)
        .border_sides([1., 0., 0., 0.], t.line);

    if let Some(task) = &ar.task {
        let frac = if task.total > 0 {
            (task.done as f32 / task.total as f32).clamp(0., 1.)
        } else {
            0.35
        };
        let label = if task.total > 0 {
            format!("{} {}/{}", task.label, task.done, task.total)
        } else {
            task.label.clone()
        };
        let cancel = task.cancel.clone();
        return bar
            .child(t.label(label, 12., 400., t.muted))
            .child(ratio_bar(frac, t.accent, t, 120.))
            .child(t.label(&task.detail, 12., 400., t.soft).grow(1.).truncate_middle())
            .child(
                t.ghost_icon_label("zip-cancel-task", "Cancel", &s.icons.x, false)
                    .h(22.)
                    .on_press(move |_: &mut State| {
                        cancel.store(true, Ordering::Relaxed);
                    }),
            );
    }

    if !ar.selected.is_empty() {
        let n = ar.selected.len();
        let bytes = engine::format_bytes(ar.selected_bytes());
        return bar
            .child(
                t.label(format!("{n} selected · {bytes}"), 12., 400., t.muted)
                    .truncate_middle(),
            )
            .child(el().grow(1.))
            .child(
                t.ghost_icon_label("zip-sel-del", "Delete", &s.icons.trash, false)
                    .h(22.)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        confirm_delete_selected(s, doc_id, tx)
                    }),
            )
            .child(
                t.ghost_icon_label("zip-sel-clear", "Unselect", &s.icons.x, false)
                    .h(22.)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        clear_selection(s, doc_id, tx)
                    }),
            );
    }

    let idx = &ar.index;
    let saved = idx.overall_savings_pct();
    let count_text = if idx.total_dirs == 0 {
        format!(
            "{} {}",
            idx.total_files,
            if idx.total_files == 1 { "file" } else { "files" }
        )
    } else {
        format!(
            "{} {} · {} {}",
            idx.total_files,
            if idx.total_files == 1 { "file" } else { "files" },
            idx.total_dirs,
            if idx.total_dirs == 1 { "folder" } else { "folders" }
        )
    };
    let mut bar = bar.child(t.label(count_text, 12., 400., t.soft).truncate_middle());

    if width >= 540. {
        bar = bar.child(t.label("·", 12., 400., t.soft)).child(t.label(
            format!(
                "{} → {}",
                engine::format_bytes(idx.total_uncompressed),
                engine::format_bytes(idx.total_compressed)
            ),
            12.,
            400.,
            t.soft,
        ));
    }
    if let Some(p) = saved {
        bar = bar.child(t.label(
            if p > 0 {
                format!("−{p}%")
            } else if p == 0 {
                "0%".into()
            } else {
                format!("+{}%", -p)
            },
            12.,
            400.,
            if p > 0 { t.good } else { t.soft },
        ));
    }
    bar = bar.child(el().grow(1.));
    if let Some(VerifyStatus::Ok(_, _)) = &ar.verify_status {
        bar = bar.child(
            row()
                .center_y()
                .gap(4.)
                .child(t.icon(&s.icons.shield_check, 12., t.good))
                .child(t.label("Verified", 12., 400., t.good)),
        );
    } else if idx.encrypted_count > 0 {
        bar = bar.child(
            row()
                .center_y()
                .gap(4.)
                .child(t.icon(&s.icons.lock, 11.5, t.soft))
                .child(t.label(format!("{} encrypted", idx.encrypted_count), 12., 400., t.soft)),
        );
    }
    bar
}

fn delete_dialog(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    paths: &[String],
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let count = paths.len();
    let has_dir = paths.iter().any(|p| ar.index.dir_stats.contains_key(p));
    let label = if count == 1 {
        let name = paths[0].rsplit('/').next().unwrap_or(&paths[0]);
        format!("Remove “{name}”?")
    } else {
        format!("Remove {count} entries?")
    };
    let desc = if has_dir {
        "Folders and all files inside them will be deleted immediately. This can’t be undone."
    } else {
        "This rewrites the archive immediately and can’t be undone."
    };
    let panel = ui::floating(col().key("zip-delete-dialog"))
        .modal(true, move |s: &mut State| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.confirm_delete = None;
            }
        })
        .w((width - 48.).min(416.))
        .padding(22.)
        .gap(8.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(t.label(label, 18., 600., t.ink).truncate_middle())
        .child(t.label(desc, 13.5, 400., t.muted).wrap())
        .child(el().h(10.))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("zip-del-cancel", "Cancel", &s.icons.x, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                ar.confirm_delete = None;
                            }
                            tx.animated();
                        }),
                )
                .child(el().grow(1.))
                .child(
                    row()
                        .key("zip-del-confirm")
                        .role("button")
                        .focusable(true)
                        .label("Delete")
                        .h(34.)
                        .px(14.)
                        .center()
                        .radius(8.)
                        .cursor(Cursor::Pointer)
                        .fill(color(if t.light { "#b9382c14" } else { "#ff94881c" }))
                        .border(1., t.bad)
                        .hover(color(if t.light { "#b9382c22" } else { "#ff94882e" }))
                        .press(t.line)
                        .child(t.label("Delete", 13.5, 600., t.bad))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            execute_delete(s, doc_id, tx)
                        }),
                ),
        );

    col()
        .key("zip-del-scrim")
        .size(width, height)
        .absolute(0., 0.)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
        .child(panel)
}

#[allow(clippy::too_many_arguments)]
fn entry_menu(
    s: &State,
    doc_id: u64,
    ar: &ArchiveState,
    target: ContextTarget,
    mx: f32,
    my: f32,
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let close_menu = |s: &mut State, doc_id: u64| {
        if let Some(ar) = s
            .docs
            .iter_mut()
            .find(|d| d.id == doc_id)
            .and_then(|d| d.archive.as_mut())
        {
            ar.context_menu = None;
        }
    };

    let menu_item = |key: &'static str, label: String, shortcut: &'static str, icon: &Pixels, danger: bool| -> El {
        let fg = if danger { t.bad } else { t.ink };
        let ic_fg = if danger { t.bad } else { t.soft };
        row()
            .key(key)
            .role("menuitem")
            .focusable(true)
            .label(label.clone())
            .cursor(Cursor::Pointer)
            .w_full()
            .h(30.)
            .px(10.)
            .gap(8.)
            .center_y()
            .radius(6.)
            .hover(t.hover)
            .press(t.line)
            .child(t.icon(icon, 14., ic_fg))
            .child(t.label(label, 13., 400., fg).grow(1.).truncate_middle())
            .child(if !shortcut.is_empty() {
                t.label(shortcut, 11.5, 400., t.soft)
            } else {
                el().size(0., 0.)
            })
    };

    let sep = || -> El {
        row().w_full().py(3.).child(el().w_full().h(1.).fill(t.line))
    };

    let mut panel = ui::floating(col().key("zip-entry-menu"))
        .role("menu")
        .w(232.)
        .px(5.)
        .py(5.)
        .gap(1.)
        .radius(10.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 28., color("#00000055"));

    let mut item_count = 0usize;
    let mut sep_count = 0usize;

    match target {
        ContextTarget::AddressBar => {
            panel = panel
                .child(
                    menu_item("zm-addr-edit", "Edit path".into(), "Alt D", &s.icons.folder, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            open_address(s, tx);
                        }),
                )
                .child(
                    menu_item("zm-addr-copy", "Copy folder path".into(), "", &s.icons.copy, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            copy_address(s, doc_id, false, tx);
                        }),
                )
                .child(
                    menu_item("zm-addr-full", "Copy full archive path".into(), "", &s.icons.copy, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            copy_address(s, doc_id, true, tx);
                        }),
                );
            item_count = 3;
        }
        ContextTarget::Background => {
            panel = panel
                .child(
                    menu_item("zm-bg-add", "Add files here…".into(), "", &s.icons.plus, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            add_files_prompt(s, doc_id, tx);
                        }),
                )
                .child(
                    menu_item("zm-bg-add-dir", "Add folder here…".into(), "", &s.icons.folder, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            let dir = s
                                .docs
                                .iter()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_ref())
                                .map(|ar| ar.current_dir.clone())
                                .unwrap_or_default();
                            add_folder_prompt_into(s, doc_id, dir, tx);
                        }),
                )
                .child(
                    menu_item("zm-bg-new-dir", "New folder…".into(), "Ctrl ⇧ N", &s.icons.folder_plus, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            open_new_folder(s, tx);
                        }),
                )
                .child(
                    menu_item("zm-bg-extract", "Extract all…".into(), "Ctrl E", &s.icons.download, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            extract_prompt(s, doc_id, vec![], String::new(), tx);
                        }),
                )
                .child(sep())
                .child(
                    menu_item("zm-bg-edit-path", "Edit path".into(), "Alt D", &s.icons.folder, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            open_address(s, tx);
                        }),
                )
                .child(
                    menu_item("zm-bg-copy", "Copy path".into(), "", &s.icons.copy, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            copy_address(s, doc_id, true, tx);
                        }),
                )
                .child(
                    menu_item("zm-bg-verify", "Test integrity".into(), "T", &s.icons.shield_check, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            start_verify(s, doc_id, tx);
                        }),
                );
            item_count = 7;
            sep_count = 1;
        }
        ContextTarget::Entry(entry_idx) => {
            let Some(entry) = ar.index.entries.get(entry_idx) else {
                return el().size(0., 0.);
            };
            let is_dir = entry.is_dir;
            let sel_count = ar.selected.len().max(1);
            let is_text = !is_dir
                && !entry.encrypted
                && (matches!(
                    ar.preview_cache.get(&entry_idx),
                    Some(CachedPreview::Text { .. })
                ) || archive::looks_like_text(&entry.name));
            let can_open = is_dir || (entry.kind_hint().is_some() && !entry.encrypted);
            let add_target = if is_dir {
                entry.path.clone()
            } else {
                entry.parent.clone()
            };
            let add_label = if is_dir {
                format!("Add files to {}…", entry.name)
            } else {
                "Add files here…".into()
            };
            let extract_label = if sel_count > 1 {
                format!("Extract ({sel_count})…")
            } else {
                "Extract…".into()
            };
            let delete_label = if sel_count > 1 {
                format!("Delete ({sel_count})…")
            } else {
                "Delete…".into()
            };

            if can_open && sel_count == 1 {
                panel = panel.child(
                    menu_item(
                        "zm-open",
                        if is_dir { "Open folder" } else { "Open in tab" }.into(),
                        "Enter",
                        if is_dir {
                            &s.icons.folder
                        } else {
                            &s.icons.file_text
                        },
                        false,
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        close_menu(s, doc_id);
                        activate_entry(s, doc_id, entry_idx, tx);
                    }),
                );
                item_count += 1;
            }

            panel = panel.child(
                menu_item("zm-extract", extract_label, "Ctrl E", &s.icons.download, false).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        close_menu(s, doc_id);
                        let (sel, prefix) = s
                            .docs
                            .iter()
                            .find(|d| d.id == doc_id)
                            .map(|d| {
                                let sel: Vec<usize> = d
                                    .archive
                                    .as_ref()
                                    .map(|ar| ar.selected.iter().copied().collect())
                                    .unwrap_or_default();
                                (sel, current_extract_prefix(d))
                            })
                            .unwrap_or_default();
                        extract_prompt(s, doc_id, sel, prefix, tx);
                    },
                ),
            );
            item_count += 1;

            panel = panel.child(sep());
            sep_count += 1;

            if is_text && sel_count == 1 {
                panel = panel.child(
                    menu_item("zm-copy-text", "Copy text".into(), "Ctrl C", &s.icons.copy, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            copy_entry_text(s, doc_id, entry_idx, tx);
                        }),
                );
                item_count += 1;
            }

            panel = panel.child(
                menu_item(
                    "zm-copy-path",
                    if sel_count > 1 {
                        format!("Copy {sel_count} paths")
                    } else {
                        "Copy path".into()
                    },
                    "",
                    &s.icons.copy,
                    false,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    close_menu(s, doc_id);
                    if sel_count > 1 {
                        copy_selected_paths(s, doc_id, tx);
                    } else {
                        copy_entry_path(s, doc_id, entry_idx, tx);
                    }
                }),
            );
            item_count += 1;

            if !is_dir && sel_count == 1 {
                panel = panel.child(
                    menu_item("zm-copy-crc", "Copy CRC-32".into(), "", &s.icons.copy, false)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            copy_entry_crc(s, doc_id, entry_idx, tx);
                        }),
                );
                item_count += 1;
            }

            panel = panel
                .child(sep())
                .child(
                    menu_item("zm-add", add_label, "", &s.icons.plus, false).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            add_files_prompt_into(s, doc_id, add_target.clone(), tx);
                        },
                    ),
                )
                .child(if sel_count == 1 {
                    menu_item("zm-rename", "Rename…".into(), "F2", &s.icons.pen, false).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            open_rename(s, doc_id, entry_idx, tx);
                        },
                    )
                } else {
                    el().size(0., 0.)
                })
                .child(
                    menu_item("zm-del", delete_label, "Del", &s.icons.trash, true).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            close_menu(s, doc_id);
                            confirm_delete_selected(s, doc_id, tx);
                        },
                    ),
                );
            item_count += if sel_count == 1 { 3 } else { 2 };
            sep_count += 1;
        }
    }

    let est_h = 10. + (item_count as f32) * 31. + (sep_count as f32) * 7.;
    let top_inset = if s.fullscreen.get() { 0. } else { tabs::HEIGHT };
    let left = mx.clamp(8., (width - 240.).max(8.));
    let top = (my - top_inset).clamp(8., (height - est_h - 8.).max(8.));

    el().key("zip-menu-scrim")
        .absolute(0., 0.)
        .size(width, height)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            close_menu(s, doc_id);
            tx.instant();
        })
        .on_secondary_press(move |s: &mut State, _, tx: &mut Tx| {
            close_menu(s, doc_id);
            tx.instant();
        })
        .child(panel.absolute(left, top))
}

fn multi_inspector(s: &State, doc_id: u64, ar: &ArchiveState, t: &Theme, w: f32) -> El {
    let mut file_count = 0usize;
    let mut dir_count = 0usize;
    let mut raw = 0u64;
    let mut packed = 0u64;
    for &idx in &ar.selected {
        if let Some(e) = ar.index.entries.get(idx) {
            if e.is_dir {
                dir_count += 1;
                let st = ar.index.stats(&e.path);
                raw = raw.saturating_add(st.uncompressed);
                packed = packed.saturating_add(st.compressed);
            } else {
                file_count += 1;
                raw = raw.saturating_add(e.uncompressed_size);
                packed = packed.saturating_add(e.compressed_size);
            }
        }
    }
    let total = ar.selected.len();
    let saved = archive::savings_pct(raw, packed);
    let breakdown = match (file_count, dir_count) {
        (f, 0) => format!("{f} {}", if f == 1 { "file" } else { "files" }),
        (0, d) => format!("{d} {}", if d == 1 { "folder" } else { "folders" }),
        (f, d) => format!(
            "{f} {} · {d} {}",
            if f == 1 { "file" } else { "files" },
            if d == 1 { "folder" } else { "folders" }
        ),
    };

    col()
        .w(w)
        .gap(12.)
        .child(
            row()
                .key("multi-head")
                .w(w)
                .gap(8.)
                .center_y()
                .child(t.icon(&s.icons.layers, 16., t.muted))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(1.)
                        .child(t.label(format!("{total} selected"), 13.5, 600., t.ink))
                        .child(t.label(breakdown, 11.5, 400., t.soft)),
                ),
        )
        .child(el().key("multi-top-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("multi-meta")
                .w(w)
                .gap(4.)
                .child(meta_row(t, "Size", engine::format_bytes(raw), t.ink, false))
                .child(meta_row(t, "Packed", engine::format_bytes(packed), t.muted, false))
                .child(meta_row(
                    t,
                    "Saved",
                    match saved {
                        Some(p) if p > 0 => format!("−{p}%"),
                        Some(0) => "0%".into(),
                        Some(p) => format!("+{}%", -p),
                        None => "—".into(),
                    },
                    if saved.is_some_and(|p| p > 0) { t.good } else { t.soft },
                    false,
                )),
        )
        .child(el().key("multi-act-div").w(w).h(1.).fill(t.line))
        .child(
            col()
                .key("multi-actions")
                .w(w)
                .gap(6.)
                .child(
                    inspector_btn(
                        "multi-extract",
                        t,
                        &s.icons.download,
                        &format!("Extract {total} items…"),
                        true,
                        false,
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let (sel, prefix) = s
                            .docs
                            .iter()
                            .find(|d| d.id == doc_id)
                            .map(|d| {
                                let sel: Vec<usize> = d
                                    .archive
                                    .as_ref()
                                    .map(|ar| ar.selected.iter().copied().collect())
                                    .unwrap_or_default();
                                (sel, current_extract_prefix(d))
                            })
                            .unwrap_or_default();
                        extract_prompt(s, doc_id, sel, prefix, tx);
                    }),
                )
                .child(
                    row()
                        .w(w)
                        .gap(6.)
                        .child(
                            inspector_btn("multi-copy", t, &s.icons.copy, "Copy paths", false, false)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    copy_selected_paths(s, doc_id, tx)
                                }),
                        )
                        .child(
                            inspector_btn("multi-del", t, &s.icons.trash, "Delete…", false, true)
                                .grow(1.)
                                .on_press(move |s: &mut State, tx: &mut Tx| {
                                    confirm_delete_selected(s, doc_id, tx)
                                }),
                        ),
                ),
        )
}

fn rename_dialog_view(
    s: &State,
    doc_id: u64,
    dlg: &RenameDialog,
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let title = if dlg.is_dir {
        "Rename folder"
    } else {
        "Rename file"
    };
    let panel = ui::floating(col().key("zip-rename-dialog"))
        .modal(true, move |s: &mut State| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.rename_dialog = None;
            }
        })
        .w((width - 48.).min(416.))
        .padding(22.)
        .gap(12.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(t.label(title, 18., 600., t.ink))
        .child(
            row()
                .w_full()
                .h(34.)
                .px(10.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .border(1., t.accent)
                .child(
                    text_input(&dlg.input, ui::sans(13.5, 400.).lh(18.))
                        .key("zip-rename-input")
                        .single_line()
                        .label("New name")
                        .placeholder(&dlg.old_name, t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(move |s: &mut State| {
                            &mut s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .unwrap()
                                .archive
                                .as_mut()
                                .unwrap()
                                .rename_dialog
                                .as_mut()
                                .unwrap()
                                .input
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| submit_rename(s, doc_id, tx)),
                ),
        )
        .child(if let Some(err) = &dlg.error {
            t.label(err, 12., 500., t.bad).wrap()
        } else {
            el().size(0., 0.)
        })
        .child(
            row()
                .w_full()
                .pt(4.)
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("zip-ren-cancel", "Cancel", &s.icons.x, false).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                ar.rename_dialog = None;
                            }
                            tx.animated();
                        },
                    ),
                )
                .child(el().grow(1.))
                .child(
                    t.primary_icon_btn("zip-ren-save", "Rename", &s.icons.check)
                        .h(34.)
                        .on_press(move |s: &mut State, tx: &mut Tx| submit_rename(s, doc_id, tx)),
                ),
        );

    col()
        .key("zip-rename-scrim")
        .size(width, height)
        .absolute(0., 0.)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
        .child(panel)
}

fn new_folder_dialog_view(
    s: &State,
    doc_id: u64,
    dlg: &NewFolderDialog,
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let sub = if dlg.parent_dir.is_empty() {
        "At archive root".to_owned()
    } else {
        format!("Inside {}/", dlg.parent_dir)
    };
    let panel = ui::floating(col().key("zip-new-folder-dialog"))
        .modal(true, move |s: &mut State| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.new_folder_dialog = None;
            }
        })
        .w((width - 48.).min(416.))
        .padding(22.)
        .gap(12.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(
            col()
                .w_full()
                .gap(2.)
                .child(t.label("New folder", 18., 600., t.ink))
                .child(t.label(sub, 12.5, 400., t.soft)),
        )
        .child(
            row()
                .w_full()
                .h(34.)
                .px(10.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .border(1., t.accent)
                .child(
                    text_input(&dlg.input, ui::sans(13.5, 400.).lh(18.))
                        .key("zip-new-folder-input")
                        .single_line()
                        .label("Folder name")
                        .placeholder("Folder name", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(move |s: &mut State| {
                            &mut s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .unwrap()
                                .archive
                                .as_mut()
                                .unwrap()
                                .new_folder_dialog
                                .as_mut()
                                .unwrap()
                                .input
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| {
                            submit_new_folder(s, doc_id, tx)
                        }),
                ),
        )
        .child(if let Some(err) = &dlg.error {
            t.label(err, 12., 500., t.bad).wrap()
        } else {
            el().size(0., 0.)
        })
        .child(
            row()
                .w_full()
                .pt(4.)
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("zip-nf-cancel", "Cancel", &s.icons.x, false).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                ar.new_folder_dialog = None;
                            }
                            tx.animated();
                        },
                    ),
                )
                .child(el().grow(1.))
                .child(
                    t.primary_icon_btn("zip-nf-save", "Create", &s.icons.folder_plus)
                        .h(34.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            submit_new_folder(s, doc_id, tx)
                        }),
                ),
        );

    col()
        .key("zip-nf-scrim")
        .size(width, height)
        .absolute(0., 0.)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
        .child(panel)
}

fn comment_dialog_view(
    s: &State,
    doc_id: u64,
    dlg: &CommentDialog,
    t: &Theme,
    width: f32,
    height: f32,
) -> El {
    let panel = ui::floating(col().key("zip-comment-dialog"))
        .modal(true, move |s: &mut State| {
            if let Some(ar) = s
                .docs
                .iter_mut()
                .find(|d| d.id == doc_id)
                .and_then(|d| d.archive.as_mut())
            {
                ar.comment_dialog = None;
            }
        })
        .w((width - 48.).min(440.))
        .padding(22.)
        .gap(12.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(t.label("Archive comment", 18., 600., t.ink))
        .child(
            row()
                .w_full()
                .h(34.)
                .px(10.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .border(1., t.accent)
                .child(
                    text_input(&dlg.input, ui::sans(13., 400.).lh(18.))
                        .key("zip-comment-edit")
                        .single_line()
                        .label("Archive comment")
                        .placeholder("Leave blank to remove comment", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(move |s: &mut State| {
                            &mut s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .unwrap()
                                .archive
                                .as_mut()
                                .unwrap()
                                .comment_dialog
                                .as_mut()
                                .unwrap()
                                .input
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| submit_comment(s, doc_id, tx)),
                ),
        )
        .child(if let Some(err) = &dlg.error {
            t.label(err, 12., 500., t.bad).wrap()
        } else {
            el().size(0., 0.)
        })
        .child(
            row()
                .w_full()
                .pt(4.)
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("zip-cm-cancel", "Cancel", &s.icons.x, false).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            if let Some(ar) = s
                                .docs
                                .iter_mut()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.archive.as_mut())
                            {
                                ar.comment_dialog = None;
                            }
                            tx.animated();
                        },
                    ),
                )
                .child(el().grow(1.))
                .child(
                    t.primary_icon_btn("zip-cm-save", "Save", &s.icons.check)
                        .h(34.)
                        .on_press(move |s: &mut State, tx: &mut Tx| submit_comment(s, doc_id, tx)),
                ),
        );

    col()
        .key("zip-cm-scrim")
        .size(width, height)
        .absolute(0., 0.)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
        .child(panel)
}
