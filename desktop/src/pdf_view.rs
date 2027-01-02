mod memory;
use crate::engine::{Kind, format_bytes};
use crate::{
    Doc, PdfFitMode, PdfSideTab, PdfViewMode, State, fit_size, pdf,
    pdf_text::{PdfRect, PdfTextRun, rotate_rect_cw},
    ui::{Theme, color, ease, sans},
};
pub(crate) use memory::{Preferences, opening_dimensions, prepare_opening_page};
use rune::{
    Color, Cursor, Curve, El, ScrollPos, ScrollSpec, Spring, SurfaceFit, TextEdit, Tx, col, el,
    row, text_input,
};
use rune_kit_core::{ScrollBar, ScrollBarStyle};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
pub(super) const TOOLBAR_H: f32 = 44.;
const TOOLBAR_WAKE: rune::WakeKey = rune::WakeKey::new(73);
const PAGE_GAP: f32 = 12.;
const ARRANGE_COUNTS: [usize; 5] = [1, 2, 4, 8, 16];
const GRID_GAP: f32 = 12.;
const GRID_LABEL_GAP: f32 = 3.;
const GRID_LABEL_H: f32 = 15.;
const GRID_OVERSCAN_FACTOR: f32 = 0.75;
const PINCH_STEP_COOLDOWN: f64 = 0.20;
const PINCH_STEP_LOG_THRESHOLD: f32 = 0.14;
const GRID_FLIP_WAKE: rune::WakeKey = rune::WakeKey::new(5);
const MOVE_SPRING_DEF: Spring = Spring::new(0.30, 0.0);
const EXIT_SPRING_DEF: Spring = Spring::new(0.24, 0.0);
const MOVE_SPRING: Curve = Curve::Spring(MOVE_SPRING_DEF);
const EXIT_SPRING: Curve = Curve::Spring(EXIT_SPRING_DEF);
const FLIP_SETTLE_SECS: f64 = 0.44;
const THUMB_STRIDE: f32 = 204.;
const THUMB_GAP: f32 = 14.;
const THUMB_MAX_W: f32 = 140.;
const THUMB_MAX_H: f32 = 168.;
const STACK_PAD_Y: f32 = PAGE_GAP;
pub(super) const STACK_PAD_X: f32 = PAGE_GAP;
pub(super) const SIDEBAR_W: f32 = 236.0;

#[derive(Clone, Copy, Debug)]
struct GridBack {
    fit_mode: PdfFitMode,
    page: usize,
    scroll: [f32; 2],
    stage: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
struct FlipEntry {
    page_idx: usize,
    from_offset: [f32; 2],
    to_offset: [f32; 2],
    from_scale: f32,
    to_scale: f32,
    leaving: bool,
    passing: bool,
}

#[derive(Clone, Debug)]
struct GridFlip {
    doc_id: u64,
    /// Frame 0 (`armed == true`) paints pages at their exact previous screen rect via
    /// `tx.instant()`. Frame 1 (`poll`) releases the spring to `(to_offset, to_scale)` via
    /// `tx.animated()` — matching Darkline's 2-frame FLIP without any layout thrashing.
    armed: bool,
    started_at: Option<f64>,
    entries: Vec<FlipEntry>,
    for_scroll: [u32; 2],
    for_fit: PdfFitMode,
    for_stage: [u32; 2],
}

#[derive(Clone, Debug)]
struct LayoutSnapshot {
    rects: HashMap<usize, [f32; 4]>, // page_idx -> screen [x, y, w, h]
}

#[derive(Clone, Debug)]
struct MarqueeDrag {
    start: [f32; 2],
    curr: [f32; 2],
    base_sel: BTreeSet<usize>,
    started: bool,
}

#[derive(Clone, Debug)]
struct PageDrag {
    indices: Vec<usize>,
    curr_x: f32,
    curr_y: f32,
    drop_slot: usize,
    started: bool,
}

#[derive(Default)]
pub(super) struct GridOps {
    back: Option<GridBack>,
    pinch: PinchStep,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    marquee: Option<MarqueeDrag>,
    page_drag: Option<PageDrag>,
    confirm_delete: bool,
    saved_pages: Option<Vec<(u32, u8)>>,
    undo: Vec<Vec<(u32, u8)>>,
    redo: Vec<Vec<(u32, u8)>>,
}

std::thread_local! {
    static GRID_FLIP: RefCell<Option<GridFlip>> = const { RefCell::new(None) };
}

const GRID_DRAG_THRESHOLD: f32 = 8.0;
const GRID_MARQUEE_THRESHOLD: f32 = 5.0;
const MAX_GRID_UNDO: usize = 30;

impl GridOps {
    pub(super) fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.saved_pages = None;
        self.confirm_delete = false;
        self.marquee = None;
        self.page_drag = None;
    }
}

fn grid_selection_for(d: &Doc) -> BTreeSet<usize> {
    if d.pdf_grid.selected.is_empty() {
        BTreeSet::from([d.page])
    } else {
        d.pdf_grid.selected.clone()
    }
}

/// Move all `selected` pages as a contiguous block (preserving their relative order)
/// so they land right before `drop_slot` (in the original array coordinates).
fn reorder_pages(
    pages: &[(u32, u8)],
    selected: &BTreeSet<usize>,
    drop_slot: usize,
) -> Option<(Vec<(u32, u8)>, BTreeSet<usize>)> {
    if pages.len() < 2 || selected.is_empty() || selected.len() >= pages.len() {
        return None;
    }
    let drop_slot = drop_slot.min(pages.len());
    let mut moved: Vec<(u32, u8)> = Vec::with_capacity(selected.len());
    let mut kept: Vec<(u32, u8)> = Vec::with_capacity(pages.len() - selected.len());
    let mut insert_at = 0usize;
    for (i, &p) in pages.iter().enumerate() {
        if selected.contains(&i) {
            moved.push(p);
        } else {
            if i < drop_slot {
                insert_at += 1;
            }
            kept.push(p);
        }
    }
    let mut out = Vec::with_capacity(pages.len());
    out.extend_from_slice(&kept[..insert_at]);
    let new_start = out.len();
    out.extend_from_slice(&moved);
    out.extend_from_slice(&kept[insert_at..]);
    if out == pages {
        return None;
    }
    let new_sel: BTreeSet<usize> = (new_start..new_start + moved.len()).collect();
    Some((out, new_sel))
}

/// Remove `selected` pages, refusing to leave a PDF with zero pages.
fn delete_pages_list(
    pages: &[(u32, u8)],
    selected: &BTreeSet<usize>,
) -> Option<(Vec<(u32, u8)>, usize)> {
    if selected.is_empty() || selected.len() >= pages.len() {
        return None;
    }
    let first_removed = *selected.iter().next().unwrap_or(&0);
    let out: Vec<(u32, u8)> = pages
        .iter()
        .enumerate()
        .filter(|(i, _)| !selected.contains(i))
        .map(|(_, &p)| p)
        .collect();
    if out.is_empty() {
        return None;
    }
    let next_focus = first_removed.min(out.len() - 1);
    Some((out, next_focus))
}

fn compute_drop_slot(
    offsets: &[(f32, f32)],
    cols: usize,
    cell_w: f32,
    grid_left: f32,
    x: f32,
    y: f32,
) -> usize {
    let total = offsets.len();
    if total == 0 || cols == 0 {
        return 0;
    }
    let extra = GRID_LABEL_GAP + GRID_LABEL_H + GRID_GAP * 0.5;
    let row_first = offsets
        .partition_point(|&(top, h)| top + h + extra < y)
        .min(total - 1);
    let row_start = (row_first / cols) * cols;
    let row_end = (row_start + cols).min(total);
    let stride = (cell_w + GRID_GAP).max(1.0);
    let rel_col = ((x - grid_left) / stride).clamp(0.0, (row_end - row_start) as f32);
    let slot_in_row = rel_col.round() as usize;
    (row_start + slot_in_row).min(total)
}

fn drop_bar_geometry(
    offsets: &[(f32, f32)],
    cols: usize,
    cell_w: f32,
    grid_left: f32,
    drop_slot: usize,
) -> Option<[f32; 4]> {
    let total = offsets.len();
    if total == 0 || cols == 0 {
        return None;
    }
    let (row_idx, col_slot) = if drop_slot >= total {
        let last = total - 1;
        (last / cols, (last % cols) + 1)
    } else {
        (drop_slot / cols, drop_slot % cols)
    };
    let row_first = (row_idx * cols).min(total - 1);
    let (row_top, row_h) = offsets[row_first];
    let x = grid_left + col_slot as f32 * (cell_w + GRID_GAP) - GRID_GAP * 0.5 - 2.0;
    Some([x, row_top, 4.0, row_h.max(24.0)])
}

fn marquee_hits(
    d: &Doc,
    offsets: &[(f32, f32)],
    cols: usize,
    cell_w: f32,
    grid_left: f32,
    stack_w: f32,
    stage_w: f32,
    stage_h: f32,
    rect: [f32; 4], // [x0, y0, x1, y1] in canvas coords
) -> BTreeSet<usize> {
    let (x0, y0, x1, y1) = (
        rect[0].min(rect[2]),
        rect[1].min(rect[3]),
        rect[0].max(rect[2]),
        rect[1].max(rect[3]),
    );
    let mut hits = BTreeSet::new();
    let first = offsets.partition_point(|&(top, h)| top + h + GRID_LABEL_GAP + GRID_LABEL_H < y0);
    let end = offsets.partition_point(|&(top, _)| top <= y1);
    for idx in first..end {
        let (orig_n, rot) = d.data.pages[idx];
        let (pw, ph) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (row_top, row_h) = offsets[idx];
        let (left, top) =
            page_sheet_origin(idx, cols, cell_w, grid_left, stack_w, row_top, row_h, pw, ph);
        let right = left + pw;
        let bottom = top + ph + GRID_LABEL_GAP + GRID_LABEL_H;
        if right >= x0 && left <= x1 && bottom >= y0 && top <= y1 {
            hits.insert(idx);
        }
    }
    hits
}

fn apply_page_mutation(s: &mut State, doc_id: u64, next_pages: Vec<(u32, u8)>, next_sel: BTreeSet<usize>, focus: usize) {
    let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
        return;
    };
    let old = std::mem::replace(&mut d.data.pages, next_pages);
    let dirty = {
        let ops = &mut d.pdf_grid;
        if ops.saved_pages.is_none() {
            ops.saved_pages = Some(old.clone());
        }
        if ops.undo.len() >= MAX_GRID_UNDO {
            ops.undo.remove(0);
        }
        ops.undo.push(old);
        ops.redo.clear();
        ops.selected = next_sel;
        ops.anchor = Some(focus);
        ops.confirm_delete = false;
        ops.saved_pages.as_deref() != Some(d.data.pages.as_slice())
    };
    d.pdf_pages_dirty = dirty;
    d.page = focus.min(d.data.pages.len().saturating_sub(1));
    d.pdf_anchor_page = d.page;
    d.pdf_anchor_frac = 0.0;
    d.pdf_page_input = TextEdit::new((d.page + 1).to_string());
    d.offsets.borrow_mut().take();
}

fn restore_grid_pages(s: &mut State, doc_id: u64, redo: bool) {
    let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else { return };
    let ops = &mut d.pdf_grid;
    let (from, to) = if redo {
        (&mut ops.redo, &mut ops.undo)
    } else {
        (&mut ops.undo, &mut ops.redo)
    };
    let Some(pages) = from.pop() else { return };
    to.push(std::mem::replace(&mut d.data.pages, pages));
    let max_idx = d.data.pages.len().saturating_sub(1);
    d.page = d.page.min(max_idx);
    d.pdf_anchor_page = d.pdf_anchor_page.min(max_idx);
    d.pdf_page_input = TextEdit::new((d.page + 1).to_string());
    d.offsets.borrow_mut().take();
    d.pdf_pages_dirty = ops.saved_pages.as_deref() != Some(d.data.pages.as_slice());
    ops.confirm_delete = false;
    ops.selected.retain(|&i| i < d.data.pages.len());
    if ops.selected.is_empty() {
        ops.selected.insert(d.page);
    }
}

fn nudge_selected_pages(s: &mut State, doc_id: u64, delta: isize) {
    let Some(d) = s.doc().filter(|d| d.id == doc_id) else {
        return;
    };
    let sel = grid_selection_for(d);
    if sel.is_empty() || sel.len() >= d.data.pages.len() {
        return;
    }
    let drop_slot = if delta < 0 {
        let first = *sel.iter().next().unwrap_or(&0);
        if first == 0 {
            return;
        }
        first - 1
    } else {
        let last = *sel.iter().next_back().unwrap_or(&0);
        if last + 1 >= d.data.pages.len() {
            return;
        }
        last + 2
    };
    if let Some((next_pages, next_sel)) = reorder_pages(&d.data.pages, &sel, drop_slot) {
        let focus = *next_sel.iter().next().unwrap_or(&0);
        apply_page_mutation(s, doc_id, next_pages, next_sel, focus);
    }
}

fn confirm_or_delete_selected(s: &mut State, doc_id: u64, force: bool) {
    let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
        return;
    };
    let sel = grid_selection_for(d);
    if sel.is_empty() || sel.len() >= d.data.pages.len() {
        d.pdf_grid.confirm_delete = false;
        s.message = "Can't delete every page in the PDF.".into();
        return;
    }
    if !force && !d.pdf_grid.confirm_delete {
        d.pdf_grid.confirm_delete = true;
        return;
    }
    if let Some((next_pages, next_focus)) = delete_pages_list(&d.data.pages, &sel) {
        let mut next_sel = BTreeSet::new();
        next_sel.insert(next_focus);
        apply_page_mutation(s, doc_id, next_pages, next_sel, next_focus);
    }
}

pub(super) fn grid_escape(s: &mut State, tx: &mut Tx) -> bool {
    let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf && !d.loading) else {
        return false;
    };
    if grid_columns(d) < 2 {
        return false;
    }
    let page = d.page;
    let handled = {
        let ops = &mut d.pdf_grid;
        if ops.confirm_delete {
            ops.confirm_delete = false;
            true
        } else if ops.selected.len() > 1 {
            ops.selected.clear();
            ops.selected.insert(page);
            ops.anchor = Some(page);
            true
        } else {
            false
        }
    };
    if handled {
        tx.animated();
    }
    handled
}

pub(super) fn grid_key(s: &mut State, key: &rune::Key, mods: rune::Mods, tx: &mut Tx) -> bool {
    use rune::Key;
    let Some(d) = s
        .doc_mut()
        .filter(|d| d.kind() == Kind::Pdf && !d.loading && d.pdf_mode == PdfViewMode::Read)
    else {
        return false;
    };
    if grid_columns(d) < 2 {
        return false;
    }
    let id = d.id;
    let total = d.data.pages.len();
    let page = d.page;
    let cols = grid_columns(d);
    let plain = !mods.alt && !mods.ctrl && !mods.cmd && !mods.shift;
    match key {
        Key::Command('a') => {
            d.pdf_grid.selected = (0..total).collect();
            d.pdf_grid.confirm_delete = false;
            tx.animated();
            true
        }
        Key::Command('z') => {
            let has_history = if mods.shift {
                !d.pdf_grid.redo.is_empty()
            } else {
                !d.pdf_grid.undo.is_empty()
            };
            if has_history {
                restore_grid_pages(s, id, mods.shift);
                tx.animated();
            }
            true
        }
        Key::Delete | Key::Backspace => {
            confirm_or_delete_selected(s, id, false);
            tx.animated();
            true
        }
        Key::Left if mods.alt => {
            nudge_selected_pages(s, id, -1);
            tx.animated();
            true
        }
        Key::Right if mods.alt => {
            nudge_selected_pages(s, id, 1);
            tx.animated();
            true
        }
        Key::Up if plain && total > 0 => {
            jump(s, page.saturating_sub(cols), tx);
            true
        }
        Key::Down if plain && total > 0 => {
            jump(s, page.saturating_add(cols).min(total - 1), tx);
            true
        }
        Key::Enter if plain && total > 0 => {
            exit_grid_to_page(s, Some(page), true, tx);
            true
        }
        _ => false,
    }
}
const SIDEBAR_CHUNK: usize = 8;
const SIDEBAR_OVERSCAN: usize = 8;
const MAX_FIND_CACHE_ENTRIES: usize = 8;
const MAX_FIND_STATE_DOCS: usize = 16;
const MAX_RUN_WIDTH_CACHE_PAGES: usize = 64;
const MAX_VISIBLE_HITS: usize = 200;

fn sidebar_width(_tab: PdfSideTab) -> f32 {
    SIDEBAR_W
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FindCacheKey {
    doc_id: u64,
    query_norm: String,
    pages_sig: u64,
    content_sig: u64,
}

#[derive(Clone, Debug, Default)]
struct FindDocState {
    last_key: Option<FindCacheKey>,
    active_idx: usize,
    pending_rect: Option<(usize, PdfRect)>,
    results_open: bool,
}

#[derive(Default)]
struct PdfFindCache {
    entries: VecDeque<(FindCacheKey, Rc<pdf::SearchResults>)>,
    doc_states: VecDeque<(u64, FindDocState)>,
}

impl PdfFindCache {
    fn doc_state_mut(&mut self, doc_id: u64) -> &mut FindDocState {
        if let Some(pos) = self.doc_states.iter().position(|(id, _)| *id == doc_id) {
            if pos + 1 != self.doc_states.len() {
                let item = self.doc_states.remove(pos).unwrap();
                self.doc_states.push_back(item);
            }
        } else {
            while self.doc_states.len() >= MAX_FIND_STATE_DOCS {
                self.doc_states.pop_front();
            }
            self.doc_states.push_back((doc_id, FindDocState::default()));
        }
        &mut self.doc_states.back_mut().unwrap().1
    }

    fn get_or_search(
        &mut self,
        key: FindCacheKey,
        search_fn: impl FnOnce() -> pdf::SearchResults,
    ) -> (Rc<pdf::SearchResults>, usize, bool) {
        let (results, cache_hit) = if key.query_norm.is_empty() {
            (Rc::new(pdf::SearchResults::default()), true)
        } else if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            let item = self.entries.remove(pos).unwrap();
            let rc = Rc::clone(&item.1);
            self.entries.push_back(item);
            (rc, true)
        } else {
            let rc = Rc::new(search_fn());
            while self.entries.len() >= MAX_FIND_CACHE_ENTRIES {
                self.entries.pop_front();
            }
            self.entries.push_back((key.clone(), Rc::clone(&rc)));
            (rc, false)
        };

        let len = results.hits.len();
        let st = self.doc_state_mut(key.doc_id);
        let query_changed = st
            .last_key
            .as_ref()
            .is_some_and(|prev| prev.query_norm != key.query_norm);
        if len == 0 || query_changed {
            st.active_idx = 0;
            st.results_open = false;
        } else if st.active_idx >= len {
            st.active_idx = len - 1;
        }
        st.last_key = Some(key);
        let active_idx = st.active_idx;
        (results, active_idx, cache_hit)
    }

    fn set_active(&mut self, doc_id: u64, key: &FindCacheKey, active_idx: usize) {
        let st = self.doc_state_mut(doc_id);
        st.last_key = Some(key.clone());
        st.active_idx = active_idx;
    }

    fn set_pending_rect(&mut self, doc_id: u64, target: Option<(usize, PdfRect)>) {
        let st = self.doc_state_mut(doc_id);
        st.pending_rect = target;
    }

    fn take_pending_rect(&mut self, doc_id: u64, page_idx: usize) -> Option<PdfRect> {
        let pos = self.doc_states.iter().position(|(id, _)| *id == doc_id)?;
        let pending = self.doc_states[pos].1.pending_rect.take()?;
        if pending.0 == page_idx {
            Some(pending.1)
        } else {
            None
        }
    }
}

type RunWidthKey = (u64, u32, usize, usize);

#[derive(Default)]
struct RunWidthCache {
    entries: VecDeque<(RunWidthKey, Rc<[f32]>)>,
}

impl RunWidthCache {
    fn get_or_measure(&mut self, doc_id: u64, orig_n: u32, runs: &[PdfTextRun]) -> Rc<[f32]> {
        let key = (doc_id, orig_n, runs.as_ptr() as usize, runs.len());
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            let item = self.entries.remove(pos).unwrap();
            let rc = Rc::clone(&item.1);
            self.entries.push_back(item);
            return rc;
        }
        let style = sans(16., 400.).tracking(0.);
        let widths: Rc<[f32]> = runs
            .iter()
            .map(|run| rune::text::measure(&run.text, &[], style, None).0)
            .collect();
        while self.entries.len() >= MAX_RUN_WIDTH_CACHE_PAGES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, Rc::clone(&widths)));
        widths
    }
}

thread_local! {
    static PDF_FIND_CACHE: RefCell<PdfFindCache> = RefCell::new(PdfFindCache::default());
    static PDF_RUN_WIDTH_CACHE: RefCell<RunWidthCache> = RefCell::new(RunWidthCache::default());
}

fn page_run_widths(doc_id: u64, orig_n: u32, runs: &[PdfTextRun]) -> Rc<[f32]> {
    PDF_RUN_WIDTH_CACHE.with(|cache| cache.borrow_mut().get_or_measure(doc_id, orig_n, runs))
}

fn sidebar_window(start: usize, total: usize) -> (usize, usize) {
    if total == 0 {
        return (0, 0);
    }
    let anchor = (start / SIDEBAR_CHUNK) * SIDEBAR_CHUNK;
    let win_start = anchor.saturating_sub(SIDEBAR_OVERSCAN).min(total);
    let win_end = (anchor + SIDEBAR_CHUNK + 16).min(total);
    (win_start, win_end)
}

fn hash_pages_sig(pages: &[(u32, u8)]) -> u64 {
    let mut h = DefaultHasher::new();
    pages.hash(&mut h);
    h.finish()
}

// The immutable source text and run arrays are installed once per document
// when extraction completes. Never walk every run while scrolling.
fn hash_content_sig(runs: &[Vec<PdfTextRun>], texts: &[String]) -> u64 {
    ((runs.len() as u64) << 32) | texts.len() as u64
}

fn find_cache_key(d: &Doc) -> FindCacheKey {
    FindCacheKey {
        doc_id: d.id,
        query_norm: d.find_input.text.trim().to_lowercase(),
        pages_sig: hash_pages_sig(&d.data.pages),
        content_sig: hash_content_sig(&d.pdf_runs, &d.pdf_texts),
    }
}

fn current_find_results(d: &Doc) -> (FindCacheKey, Rc<pdf::SearchResults>, usize) {
    let key = find_cache_key(d);
    let (results, active_idx, _) = PDF_FIND_CACHE.with(|cache| {
        cache.borrow_mut().get_or_search(key.clone(), || {
            pdf::search_document(&d.pdf_runs, &d.pdf_texts, &d.data.pages, &d.find_input.text)
        })
    });
    (key, results, active_idx)
}

fn take_pending_find_rect(doc_id: u64, page_idx: usize) -> Option<PdfRect> {
    PDF_FIND_CACHE.with(|cache| cache.borrow_mut().take_pending_rect(doc_id, page_idx))
}

fn wrap_hit_index(len: usize, current: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = current.min(len - 1) as isize;
    (cur + delta).rem_euclid(len as isize) as usize
}

fn hit_window(total: usize, active: usize, max_visible: usize) -> (usize, usize) {
    if total == 0 || max_visible == 0 {
        return (0, 0);
    }
    if total <= max_visible {
        return (0, total);
    }
    let clamped = active.min(total - 1);
    let half = max_visible / 2;
    let start = clamped
        .saturating_sub(half)
        .min(total.saturating_sub(max_visible));
    (start, start + max_visible)
}

fn match_counter_text(
    query_empty: bool,
    active_idx: usize,
    total: usize,
    truncated: bool,
) -> String {
    if query_empty {
        String::new()
    } else if total == 0 {
        "No matches".into()
    } else {
        let plus = if truncated { "+" } else { "" };
        format!("{} / {}{}", active_idx.min(total - 1) + 1, total, plus)
    }
}

fn find_scroll_x(d: &Doc, idx: usize, rect: Option<PdfRect>, viewport: f32) -> f32 {
    let stack = stack_width(d);
    let Some(rect) = rect.filter(|_| stack > viewport) else {
        return 0.;
    };
    let (n, r) = d.data.pages[idx];
    let page_width = page_dimensions(d, n, r, viewport, d.pdf_height).0;
    let hit = rotate_rect_cw(rect, r);
    let left = (stack - page_width) / 2. + hit.x * page_width;
    let right = left + hit.w * page_width;
    let previous = d.pdf_scroll[0];
    if left >= previous + 12. && right <= previous + viewport - 12. {
        return previous;
    }
    ((left + right - viewport) * 0.5).clamp(0., stack - viewport)
}

fn find_scroll_y(
    page_top: f32,
    page_h: f32,
    rect: Option<PdfRect>,
    rot: u8,
    viewport_h: f32,
    mode: PdfFitMode,
) -> f32 {
    if mode == PdfFitMode::Page {
        return fit_scroll_y(page_top, page_h, viewport_h, mode);
    }
    if let Some(base_rect) = rect {
        let dr = rotate_rect_cw(base_rect, rot);
        let center_y = page_top + (dr.y + dr.h * 0.5) * page_h;
        // Keep the preceding page out of view for matches near the header.
        (center_y - viewport_h * 0.35)
            .max(page_top - STACK_PAD_Y)
            .max(0.)
    } else {
        (page_top - STACK_PAD_Y * 0.5).max(0.0)
    }
}

pub(super) fn page_ratio(d: &Doc, orig_n: u32, rot: u8) -> f32 {
    let base = d
        .pdf_ratios
        .get(orig_n.saturating_sub(1) as usize)
        .copied()
        .unwrap_or(8.5 / 11.0);
    if rot % 2 == 1 {
        1.0 / base.max(0.25)
    } else {
        base.max(0.25)
    }
}

pub(super) fn page_dimensions(
    d: &Doc,
    orig_n: u32,
    rot: u8,
    stage_w: f32,
    stage_h: f32,
) -> (f32, f32) {
    let r = page_ratio(d, orig_n, rot);
    let w = match d.pdf_fit_mode {
        PdfFitMode::Width => (stage_w - STACK_PAD_X * 2.).max(240.),
        PdfFitMode::Page => fit_page_width(r, stage_w, stage_h),
        PdfFitMode::Grid(_) => grid_page_width(r, stage_w, stage_h, grid_columns(d)),
        PdfFitMode::Custom(z) => custom_width(page_size(d, orig_n), rot, z),
    };
    (w, w / r)
}

fn fit_page_width(ratio: f32, w: f32, h: f32) -> f32 {
    ((h - STACK_PAD_Y * 2.).max(220.) * ratio).min((w - STACK_PAD_X * 2.).max(240.))
}

fn grid_cell_width(w: f32, cols: usize) -> f32 {
    ((w - GRID_GAP) / cols as f32 - GRID_GAP).max(1.)
}

fn grid_page_width(ratio: f32, w: f32, h: f32, cols: usize) -> f32 {
    let fit = fit_page_width(ratio, w, h);
    if cols == 1 {
        return fit;
    }
    // Even on ultrawide windows, entering two columns must shrink the sheet.
    grid_cell_width(w, cols).min(fit / 1.2 * 2. / cols as f32)
}

fn max_grid_cols(total_pages: usize) -> usize {
    if total_pages >= 12 {
        16
    } else if total_pages >= 5 {
        8
    } else if total_pages >= 3 {
        4
    } else if total_pages >= 2 {
        2
    } else {
        1
    }
}

// A zoom percentage is a reading preference. Only explicit overview steps
// change the column count, so resizing or opening a sidebar cannot enter it.
pub(super) fn grid_columns(d: &Doc) -> usize {
    let PdfFitMode::Grid(requested) = d.pdf_fit_mode else {
        return 1;
    };
    let limit = requested.min(max_grid_cols(d.data.pages.len()));
    ARRANGE_COUNTS.into_iter().rev().find(|&n| n <= limit).unwrap_or(1)
}

pub(super) fn preview_edge(d: &Doc, key: (u32, u8), stage_w: f32, stage_h: f32) -> u32 {
    if grid_columns(d) < 2 {
        return pdf::PREVIEW_EDGE;
    }
    let (pw, ph) = page_dimensions(d, key.0, key.1, stage_w, stage_h);
    let raw = (pw.max(ph) * d.pdf_scale.clamp(1.0, 2.0)).ceil() as u32;
    let bucketed = raw.clamp(64, pdf::PREVIEW_EDGE).div_ceil(64) * 64;
    bucketed.min(pdf::PREVIEW_EDGE)
}

fn grid_geometry(d: &Doc, stage_w: f32, stage_h: f32) -> (usize, f32, f32, f32) {
    let cols = grid_columns(d);
    if cols <= 1 {
        let cell_w = d
            .data
            .pages
            .first()
            .map(|&(n, r)| page_dimensions(d, n, r, stage_w, stage_h).0)
            .unwrap_or(0.0);
        return (1, cell_w, cell_w, ((stage_w - cell_w) * 0.5).max(STACK_PAD_X));
    }
    let cell_w = grid_cell_width(stage_w, cols);
    let grid_w = cols as f32 * cell_w + (cols - 1) as f32 * GRID_GAP;
    let stack_w = stage_w.max(grid_w + 2.0 * GRID_GAP);
    let grid_left = ((stack_w - grid_w) * 0.5).max(GRID_GAP);
    (cols, cell_w, grid_w, grid_left)
}

fn grid_row_step_extra() -> f32 {
    GRID_LABEL_GAP + GRID_LABEL_H + GRID_GAP
}

fn page_sheet_origin(
    idx: usize,
    cols: usize,
    cell_w: f32,
    grid_left: f32,
    stack_w: f32,
    row_top: f32,
    row_h: f32,
    pw: f32,
    ph: f32,
) -> (f32, f32) {
    if cols >= 2 {
        let col = idx % cols;
        let cell_left = grid_left + col as f32 * (cell_w + GRID_GAP);
        (cell_left + (cell_w - pw) * 0.5, row_top + (row_h - ph) * 0.5)
    } else {
        (((stack_w - pw) * 0.5).max(STACK_PAD_X), row_top)
    }
}

fn save_grid_back(d: &mut Doc) {
    d.pdf_grid.back = Some(GridBack {
        fit_mode: d.pdf_fit_mode,
        page: d.page,
        scroll: d.pdf_scroll,
        stage: [d.pdf_last_stage_w, d.pdf_height],
    });
    d.pdf_grid.selected = BTreeSet::from([d.page]);
    d.pdf_grid.anchor = Some(d.page);
    d.pdf_grid.confirm_delete = false;
}

fn clear_grid_flip(doc_id: Option<u64>) {
    GRID_FLIP.with(|slot| {
        let mut g = slot.borrow_mut();
        if doc_id.is_none() || g.as_ref().is_some_and(|f| Some(f.doc_id) == doc_id) {
            *g = None;
        }
    });
}

fn flip_is_live_for(flip: &GridFlip, d: &Doc, stage_w: f32, stage_h: f32) -> bool {
    flip.doc_id == d.id
        && flip.for_fit == d.pdf_fit_mode
        && flip.for_scroll == [d.pdf_scroll[0].to_bits(), d.pdf_scroll[1].to_bits()]
        && flip.for_stage == [stage_w.to_bits(), stage_h.to_bits()]
}

fn sample_flip_entry(entry: &FlipEntry, started_at: Option<f64>, now: f64) -> ([f32; 2], f32) {
    let Some(t0) = started_at else {
        return (entry.from_offset, entry.from_scale);
    };
    let t = (now - t0).max(0.0) as f32;
    let sp = if entry.leaving {
        EXIT_SPRING_DEF
    } else {
        MOVE_SPRING_DEF
    };
    let dx = sp.sample(entry.from_offset[0], 0.0, entry.to_offset[0], t).0;
    let dy = sp.sample(entry.from_offset[1], 0.0, entry.to_offset[1], t).0;
    let sc = sp.sample(entry.from_scale, 0.0, entry.to_scale, t).0;
    ([dx, dy], sc)
}

fn just_off(at: [f32; 2], size: [f32; 2], stage_w: f32, stage_h: f32) -> [f32; 2] {
    [
        at[0].clamp(-size[0] - GRID_GAP, stage_w + GRID_GAP),
        at[1].clamp(-size[1] - GRID_GAP, stage_h + GRID_GAP),
    ]
}

fn canvas_height(d: &Doc, offsets: &[(f32, f32)], cols: usize, stage_h: f32) -> f32 {
    let total = d.data.pages.len();
    if total == 0 {
        return stage_h;
    }
    if cols >= 2 {
        let (last_top, last_h) = offsets[total - 1];
        (last_top + last_h + GRID_LABEL_GAP + GRID_LABEL_H + GRID_GAP).max(stage_h)
    } else if d.pdf_fit_mode == PdfFitMode::Page {
        (total as f32 * stage_h).max(stage_h)
    } else {
        let (last_top, last_h) = offsets[total - 1];
        (last_top + last_h + STACK_PAD_Y).max(stage_h)
    }
}

fn visible_page_span(
    offsets: &[(f32, f32)],
    cols: usize,
    scroll_y: f32,
    stage_h: f32,
) -> (usize, usize) {
    let total = offsets.len();
    if total == 0 {
        return (0, 0);
    }
    let sy = scroll_y.max(0.0);
    let extra = if cols >= 2 {
        GRID_LABEL_GAP + GRID_LABEL_H
    } else {
        0.0
    };
    let first = offsets
        .partition_point(|&(top, h)| top + h + extra < sy - 1.0)
        .min(total.saturating_sub(1));
    let last = offsets
        .partition_point(|&(top, _)| top <= sy + stage_h + 1.0)
        .min(total)
        .max(first + 1);
    if cols >= 2 {
        let first_row = first / cols;
        let end_row = last.div_ceil(cols).min(total.div_ceil(cols));
        (first_row * cols, (end_row * cols).min(total))
    } else {
        (first, last)
    }
}

fn capture_layout_snapshot(d: &Doc, stage_w: f32, stage_h: f32, now: f64) -> LayoutSnapshot {
    let offsets = page_top_offsets(d, stage_w, stage_h);
    let (cols, cell_w, _grid_w, grid_left) = grid_geometry(d, stage_w, stage_h);
    let stack_w = stack_width(d);
    let (start, end) = visible_page_span(&offsets, cols, d.pdf_scroll[1], stage_h);
    let active_flip = GRID_FLIP.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|f| flip_is_live_for(f, d, stage_w, stage_h))
            .cloned()
    });
    let mut rects = HashMap::with_capacity(end.saturating_sub(start));
    for idx in start..end {
        let (orig_n, rot) = d.data.pages[idx];
        let (pw, ph) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (row_top, row_h) = offsets[idx];
        let (left, top) =
            page_sheet_origin(idx, cols, cell_w, grid_left, stack_w, row_top, row_h, pw, ph);
        let (dx, dy, sc) = if let Some(fl) = active_flip.as_ref()
            && let Some(entry) = fl.entries.iter().find(|e| e.page_idx == idx)
        {
            let ([ox, oy], s) = sample_flip_entry(entry, fl.started_at, now);
            (ox, oy, s)
        } else {
            (0.0, 0.0, 1.0)
        };
        rects.insert(
            idx,
            [
                left - d.pdf_scroll[0] + dx,
                top - d.pdf_scroll[1] + dy,
                pw * sc,
                ph * sc,
            ],
        );
    }
    LayoutSnapshot { rects }
}

fn start_grid_flip(
    d: &mut Doc,
    before: &LayoutSnapshot,
    target_scroll: [f32; 2],
    stage_w: f32,
    stage_h: f32,
    tx: &mut Tx,
) {
    let offsets = page_top_offsets(d, stage_w, stage_h);
    let (cols, cell_w, _grid_w, grid_left) = grid_geometry(d, stage_w, stage_h);
    let stack_w = stack_width(d);
    let content_h = canvas_height(d, &offsets, cols, stage_h);
    let max_sx = (stack_w - stage_w).max(0.0);
    let max_sy = (content_h - stage_h).max(0.0);
    let clamped_scroll = [
        target_scroll[0].clamp(0.0, max_sx),
        target_scroll[1].clamp(0.0, max_sy),
    ];
    d.pdf_scroll = clamped_scroll;
    tx.scroll_to_instant(
        &format!("pdf-read-scroll-{}", d.id),
        clamped_scroll[0],
        clamped_scroll[1],
    );
    tx.instant();

    let (vis_start, vis_end) = visible_page_span(&offsets, cols, clamped_scroll[1], stage_h);
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for idx in vis_start..vis_end {
        seen.insert(idx);
        let (orig_n, rot) = d.data.pages[idx];
        let (pw, ph) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (row_top, row_h) = offsets[idx];
        let (left, top) =
            page_sheet_origin(idx, cols, cell_w, grid_left, stack_w, row_top, row_h, pw, ph);
        let place = [left - clamped_scroll[0], top - clamped_scroll[1]];
        if let Some(&[ox, oy, ow, _oh]) = before.rects.get(&idx) {
            let s0 = (ow / pw.max(1.0)).clamp(0.05, 16.0);
            entries.push(FlipEntry {
                page_idx: idx,
                from_offset: [ox - place[0], oy - place[1]],
                to_offset: [0.0, 0.0],
                from_scale: s0,
                to_scale: 1.0,
                leaving: false,
                passing: false,
            });
        } else {
            let off_start = just_off(place, [pw, ph], stage_w, stage_h);
            let dy = if off_start[1] == place[1] {
                if place[1] < stage_h * 0.5 {
                    -ph - GRID_GAP
                } else {
                    stage_h + GRID_GAP
                }
            } else {
                off_start[1]
            };
            entries.push(FlipEntry {
                page_idx: idx,
                from_offset: [off_start[0] - place[0], dy - place[1]],
                to_offset: [0.0, 0.0],
                from_scale: 0.96,
                to_scale: 1.0,
                leaving: false,
                passing: true,
            });
        }
    }

    for (&idx, &[ox, oy, ow, oh]) in &before.rects {
        if seen.contains(&idx) || idx >= d.data.pages.len() {
            continue;
        }
        let (orig_n, rot) = d.data.pages[idx];
        let (pw, ph) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (row_top, row_h) = offsets[idx];
        let (left, top) =
            page_sheet_origin(idx, cols, cell_w, grid_left, stack_w, row_top, row_h, pw, ph);
        let place = [left - clamped_scroll[0], top - clamped_scroll[1]];
        let s0 = (ow / pw.max(1.0)).clamp(0.05, 16.0);
        let exit_at = just_off(place, [ow, oh], stage_w, stage_h);
        entries.push(FlipEntry {
            page_idx: idx,
            from_offset: [ox - place[0], oy - place[1]],
            to_offset: [exit_at[0] - place[0], exit_at[1] - place[1]],
            from_scale: s0,
            to_scale: s0,
            leaving: true,
            passing: true,
        });
    }

    let flip = GridFlip {
        doc_id: d.id,
        armed: true,
        started_at: None,
        entries,
        for_scroll: [clamped_scroll[0].to_bits(), clamped_scroll[1].to_bits()],
        for_fit: d.pdf_fit_mode,
        for_stage: [stage_w.to_bits(), stage_h.to_bits()],
    };
    GRID_FLIP.with(|slot| *slot.borrow_mut() = Some(flip));
    tx.wake_at_key(GRID_FLIP_WAKE, tx.clock() + 0.001);
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let toolbar_changed = s.pdf_toolbar.poll(now, tx);
    poll_grid(s, now, tx) || toolbar_changed
}

/// Drives the 2-frame Darkline FLIP animation for PDF grid transitions (`1 <-> 2 <-> 4 <-> 8 <-> 16`).
fn poll_grid(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let active_id = s.doc().filter(|d| d.kind() == Kind::Pdf).map(|d| d.id);
    let action = GRID_FLIP.with(|slot| {
        let mut g = slot.borrow_mut();
        let Some(fl) = g.as_mut() else {
            return 0u8;
        };
        if active_id != Some(fl.doc_id) {
            *g = None;
            return 0u8;
        }
        if fl.armed {
            fl.armed = false;
            fl.started_at = Some(now);
            return 1u8;
        }
        if fl
            .started_at
            .is_some_and(|t0| now >= t0 + FLIP_SETTLE_SECS)
        {
            *g = None;
            return 2u8;
        }
        0u8
    });
    match action {
        1 => {
            tx.animated();
            tx.wake_at_key(GRID_FLIP_WAKE, now + FLIP_SETTLE_SECS);
            true
        }
        // Rebuild once to remove exit sheets and restore the grid hit targets.
        2 => true,
        _ => false,
    }
}

pub(super) fn page_top_offsets(
    d: &Doc,
    stage_w: f32,
    stage_h: f32,
) -> std::sync::Arc<Vec<(f32, f32)>> {
    let key = (
        stage_w,
        stage_h,
        d.pdf_fit_mode,
        d.data.pages.first().map_or(0, |p| p.1),
    );
    if let Some((prev, offsets, _)) = &*d.offsets.borrow()
        && *prev == key
    {
        return offsets.clone();
    }

    let (cols, _cell_w, grid_w, _grid_left) = grid_geometry(d, stage_w, stage_h);
    let mut y = STACK_PAD_Y;
    let mut widest = stage_w;
    let mut out = Vec::with_capacity(d.data.pages.len());
    if cols >= 2 {
        widest = widest.max(grid_w + 2. * GRID_GAP);
        let extra = grid_row_step_extra();
        for chunk in d.data.pages.chunks(cols) {
            let mut row_h = 0.0f32;
            for &(orig_n, rot) in chunk {
                let (_, h) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
                row_h = row_h.max(h);
            }
            for _ in chunk {
                out.push((y, row_h));
            }
            y += row_h + extra;
        }
    } else {
        for &(orig_n, rot) in &d.data.pages {
            let (w, h) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
            widest = widest.max(w + 2. * STACK_PAD_X);
            // A whole viewport per sheet also centers short landscape pages at
            // the beginning and end of the document, where scroll would clamp.
            let top = if d.pdf_fit_mode == PdfFitMode::Page {
                out.len() as f32 * stage_h + (stage_h - h) * 0.5
            } else {
                y
            };
            out.push((top, h));
            y += h + PAGE_GAP;
        }
    }
    let out = std::sync::Arc::new(out);
    *d.offsets.borrow_mut() = Some((key, out.clone(), widest));
    out
}

fn scroll_to_page(s: &mut State, target_idx: usize, stage_w: f32, stage_h: f32, tx: &mut Tx) {
    let doc_id = {
        let Some(d) = s.doc_mut() else { return };
        if d.data.pages.is_empty() {
            return;
        }
        let idx = target_idx.min(d.data.pages.len() - 1);
        d.page = idx;
        d.pdf_anchor_page = idx;
        d.pdf_anchor_frac = 0.0;
        d.pdf_pending_scroll = None;
        if grid_columns(d) >= 2 {
            d.pdf_grid.selected.clear();
            d.pdf_grid.selected.insert(idx);
            d.pdf_grid.anchor = Some(idx);
            d.pdf_grid.confirm_delete = false;
        }
        PDF_FIND_CACHE.with(|cache| cache.borrow_mut().set_pending_rect(d.id, None));
        d.pdf_page_input = TextEdit::new((idx + 1).to_string());
        let offsets = page_top_offsets(d, stage_w, stage_h);
        let y = offsets
            .get(idx)
            .map(|&(top, page_h)| fit_scroll_y(top, page_h, stage_h, d.pdf_fit_mode))
            .unwrap_or(0.0);
        d.pdf_scroll = [0., y];
        tx.scroll_to_instant(&format!("pdf-read-scroll-{}", d.id), 0., y);
        d.id
    };
    s.schedule_pdf_pages(doc_id, stage_w);
}

pub(super) fn next_match(s: &mut State, delta: isize, tx: &mut Tx) {
    let Some(d) = s.doc() else { return };
    navigate_find(s, Some(delta), None, d.pdf_last_stage_w, d.pdf_height, tx);
}

fn navigate_find(
    s: &mut State,
    delta: Option<isize>,
    exact: Option<usize>,
    stage_w: f32,
    stage_h: f32,
    tx: &mut Tx,
) {
    let doc_id = {
        let Some(d) = s.doc_mut() else { return };
        if d.data.pages.is_empty() {
            return;
        }
        let (key, results, cur_idx) = current_find_results(d);
        if results.hits.is_empty() {
            PDF_FIND_CACHE.with(|cache| {
                let mut c = cache.borrow_mut();
                c.set_active(d.id, &key, 0);
                c.set_pending_rect(d.id, None);
            });
            return;
        }
        let next_idx = if let Some(target) = exact {
            target.min(results.hits.len() - 1)
        } else {
            wrap_hit_index(results.hits.len(), cur_idx, delta.unwrap_or(0))
        };
        let hit = &results.hits[next_idx];
        PDF_FIND_CACHE.with(|cache| {
            cache.borrow_mut().set_active(d.id, &key, next_idx);
        });

        let idx = hit.page_idx.min(d.data.pages.len() - 1);
        let rot = d.data.pages[idx].1;
        let anchor_frac = hit
            .rect
            .map(|r| rotate_rect_cw(r, rot).y.clamp(0.0, 1.0))
            .unwrap_or(0.0);

        if d.pdf_mode == PdfViewMode::Reflow {
            d.page = idx;
            d.pdf_anchor_page = idx;
            d.pdf_anchor_frac = anchor_frac;
            d.pdf_reflow_progress = None;
            // Keep the same match if the reader explicitly returns to the sheets.
            d.pdf_pending_scroll = Some(idx);
            PDF_FIND_CACHE.with(|cache| {
                cache
                    .borrow_mut()
                    .set_pending_rect(d.id, hit.rect.map(|r| (idx, r)))
            });
            reveal_reflow_hit(d.id, idx, tx);
            return;
        }
        d.page = idx;
        d.pdf_page_input = TextEdit::new((idx + 1).to_string());
        d.pdf_pending_scroll = None;
        PDF_FIND_CACHE.with(|cache| cache.borrow_mut().set_pending_rect(d.id, None));
        let offsets = page_top_offsets(d, stage_w, stage_h);
        let x = find_scroll_x(d, idx, hit.rect, stage_w);
        let y = offsets
            .get(idx)
            .map(|&(top, h)| {
                if d.pdf_fit_mode != PdfFitMode::Page
                    && let Some(r) = hit.rect
                {
                    let r = rotate_rect_cw(r, rot);
                    let local_y = top + r.y * h - d.pdf_scroll[1];
                    if local_y >= 12. && local_y + r.h * h <= stage_h - 12. {
                        return d.pdf_scroll[1];
                    }
                }
                find_scroll_y(top, h, hit.rect, rot, stage_h, d.pdf_fit_mode)
            })
            .unwrap_or(0.);
        if y != d.pdf_scroll[1] {
            d.pdf_anchor_page = idx;
            let (top, height) = offsets[idx];
            d.pdf_anchor_frac = if d.pdf_fit_mode == PdfFitMode::Page {
                0.
            } else {
                ((y + STACK_PAD_Y - top) / height.max(1.)).clamp(0., 1.)
            };
        }
        d.pdf_scroll = [x, y];
        tx.scroll_to_instant(format!("pdf-read-scroll-{}", d.id), x, y);
        d.id
    };
    s.schedule_pdf_pages(doc_id, stage_w);
}

fn fit_scroll_y(top: f32, page_h: f32, stage_h: f32, mode: PdfFitMode) -> f32 {
    match mode {
        PdfFitMode::Page => (top - ((stage_h - page_h) * 0.5).max(STACK_PAD_Y)).max(0.0),
        _ => (top - STACK_PAD_Y).max(0.0),
    }
}

fn mounted_range(offsets: &[(f32, f32)], center: usize, stage_h: f32) -> (usize, usize) {
    if offsets.is_empty() {
        return (0, 0);
    }
    let center = center.min(offsets.len() - 1);
    let y = offsets[center].0;
    let start = offsets.partition_point(|&(top, h)| top + h < y - stage_h * 2.);
    let end = offsets.partition_point(|&(top, _)| top <= y + offsets[center].1 + stage_h * 2.);
    (start, end)
}

fn viewport_changed(d: &Doc, w: f32, h: f32) -> bool {
    d.pdf_height > 0. && ((d.pdf_last_stage_w - w).abs() > 0.01 || (d.pdf_height - h).abs() > 0.01)
}

fn anchor_y(d: &Doc, next_stage_w: f32, next_stage_h: f32) -> f32 {
    let idx = d.pdf_anchor_page.min(d.data.pages.len().saturating_sub(1));
    let frac = d.pdf_anchor_frac.clamp(0.0, 1.0);
    let offsets = page_top_offsets(d, next_stage_w, next_stage_h);
    offsets
        .get(idx)
        .map(|&(top, h)| {
            if d.pdf_fit_mode == PdfFitMode::Page {
                // Keep the displacement within the whole slot, including
                // whitespace above and below landscape sheets.
                (idx as f32 + frac) * next_stage_h
            } else {
                (top + frac * h - STACK_PAD_Y).max(0.)
            }
        })
        .unwrap_or(0.0)
}

// Keep the reading position through every intermediate size of a window resize.
// In page mode the entire slot scales, including its margins. At custom zoom
// the paper stays the same size, so both pan coordinates are already correct.
fn resized_offset(d: &Doc, w: f32, h: f32) -> [f32; 2] {
    match d.pdf_fit_mode {
        PdfFitMode::Width | PdfFitMode::Grid(_) => [0., anchor_y(d, w, h)],
        PdfFitMode::Page => [0., d.pdf_scroll[1] / d.pdf_height * h],
        PdfFitMode::Custom(_) => d.pdf_scroll,
    }
}

/// Immediately preserve the exact visible page & vertical fraction when sidebar, drawer,
/// search/hint bar, or rotation changes page heights or widths.
pub(super) fn restore_pdf_anchor(s: &mut State, next_stage_w: f32, next_stage_h: f32, tx: &mut Tx) {
    let doc_id = {
        let Some(d) = s.doc_mut() else { return };
        if d.data.pages.is_empty() {
            return;
        }
        let y = anchor_y(d, next_stage_w, next_stage_h);
        let x = d.pdf_scroll[0].clamp(0., (stack_width(d) - next_stage_w).max(0.));
        d.pdf_scroll = [x, y];
        tx.scroll_to_instant(&format!("pdf-read-scroll-{}", d.id), x, y);
        d.id
    };
    s.schedule_pdf_pages(doc_id, next_stage_w);
}

fn page_display_scale(d: &Doc, orig_n: u32, rot: u8, pw: f32, ph: f32) -> f32 {
    let page_w_pt = d
        .pdf_runs
        .get(orig_n.saturating_sub(1) as usize)
        .and_then(|v| v.first())
        .map(|r| r.page_w)
        .unwrap_or(612.0)
        .max(1.0);
    if rot % 2 == 1 {
        ph / page_w_pt
    } else {
        pw / page_w_pt
    }
}

pub(super) fn toggle_fullscreen(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut() {
        if d.pdf_mode == PdfViewMode::Read {
            d.pdf_resume = Some((d.pdf_anchor_page, d.pdf_anchor_frac));
        }
        tx.toggle_full_screen();
    }
}

pub type LayoutCache = RefCell<
    Option<(
        (f32, f32, PdfFitMode, u8),
        std::sync::Arc<Vec<(f32, f32)>>,
        f32,
    )>,
>;
fn page_size(d: &Doc, n: u32) -> Option<(f32, f32)> {
    d.pdf_meta.sizes.get(n.saturating_sub(1) as usize).copied()
}
fn natural_width(size: Option<(f32, f32)>, r: u8) -> f32 {
    let size = size.unwrap_or((612., 792.));
    (if r % 2 == 0 { size.0 } else { size.1 }) * 96. / 72.
}
fn custom_width(size: Option<(f32, f32)>, r: u8, z: f32) -> f32 {
    (natural_width(size, r) * z).clamp(96., 8192.)
}
fn scale(d: &Doc, width: f32, height: f32) -> f32 {
    let Some(&(n, r)) = d.data.pages.get(d.page) else {
        return 1.;
    };
    page_dimensions(d, n, r, width, height).0 / natural_width(page_size(d, n), r)
}
fn fit(s: &mut State, mode: PdfFitMode, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    if matches!(mode, PdfFitMode::Custom(_)) || matches!(d.pdf_fit_mode, PdfFitMode::Custom(_)) {
        tx.instant();
    }
    clear_grid_flip(Some(d.id));
    d.pdf_grid.back = None;
    d.pdf_fit_mode = mode;
    let page = d.page;
    jump(s, page, tx);
}

pub(super) fn stack_width(d: &Doc) -> f32 {
    d.offsets
        .borrow()
        .as_ref()
        .map_or(d.pdf_last_stage_w, |layout| layout.2)
}

fn next_arrange_count(cols: usize, max_cols: usize, zoom_in: bool) -> usize {
    if zoom_in {
        ARRANGE_COUNTS
            .iter()
            .copied()
            .rev()
            .find(|&n| n < cols && n <= max_cols)
            .unwrap_or(1)
    } else {
        ARRANGE_COUNTS
            .iter()
            .copied()
            .find(|&n| n > cols && n <= max_cols)
            .unwrap_or(cols)
    }
}

fn exit_grid_to_page(s: &mut State, target_page: Option<usize>, animate: bool, tx: &mut Tx) {
    let doc_id = {
        let Some(d) = s.doc_mut() else { return };
        if d.data.pages.is_empty() {
            return;
        }
        let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
        let before = animate.then(|| capture_layout_snapshot(d, w, h, tx.clock()));
        let back = d.pdf_grid.back.take();
        // Always honor an explicit target page or the user's currently focused grid page.
        let idx = target_page.unwrap_or(d.page).min(d.data.pages.len() - 1);
        let restore_mode = back.map(|b| b.fit_mode).unwrap_or(PdfFitMode::Page);
        d.pdf_fit_mode = restore_mode;
        d.page = idx;
        d.pdf_anchor_page = idx;
        d.pdf_anchor_frac = 0.0;
        d.pdf_pending_scroll = None;
        d.pdf_page_input = TextEdit::new((idx + 1).to_string());
        let [sx, sy] = if let Some(b) = back
            && b.page == idx
            && b.stage == [w, h]
            && b.fit_mode == restore_mode
        {
            b.scroll
        } else {
            let offsets = page_top_offsets(d, w, h);
            let y = offsets
                .get(idx)
                .map(|&(top, ph)| fit_scroll_y(top, ph, h, d.pdf_fit_mode))
                .unwrap_or(0.0);
            [0.0, y]
        };
        if let Some(before) = before.as_ref() {
            start_grid_flip(d, before, [sx, sy], w, h, tx);
        } else {
            clear_grid_flip(Some(d.id));
            d.pdf_scroll = [sx, sy];
            tx.scroll_to_instant(&format!("pdf-read-scroll-{}", d.id), sx, sy);
        }
        d.id
    };
    let w = s.doc().map(|d| d.pdf_last_stage_w).unwrap_or(0.0);
    s.schedule_pdf_pages(doc_id, w);
}

#[derive(Default)]
struct PinchStep {
    last_event: f64,
    blocked_until: f64,
    distance: f32,
}

impl PinchStep {
    fn pause(&mut self, now: f64) {
        self.distance = 0.;
        self.last_event = now;
        self.blocked_until = now + PINCH_STEP_COOLDOWN;
    }

    fn ready(&mut self, now: f64, factor: f32) -> bool {
        let delta = factor.ln();
        if now - self.last_event > 0.35 || self.distance * delta < 0. {
            self.distance = 0.;
        }
        self.last_event = now;
        if now < self.blocked_until {
            return false;
        }
        self.distance += delta;
        if self.distance.abs() < PINCH_STEP_LOG_THRESHOLD {
            return false;
        }
        self.pause(now);
        true
    }
}

fn zoom_at(s: &mut State, factor: f32, pointer: Option<[f32; 2]>, continuous: bool, tx: &mut Tx) {
    if !factor.is_finite() || factor <= 0. || (factor - 1.).abs() < 1e-5 {
        tx.live_only();
        return;
    }
    let Some(d) = s.doc_mut() else { return };
    if d.data.pages.is_empty() {
        return;
    }
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    let total = d.data.pages.len();
    let max_cols = max_grid_cols(total);
    let old = page_top_offsets(d, w, h);
    let (old_cols, old_cell_w, _old_grid_w, old_grid_left) = grid_geometry(d, w, h);
    let [x, y] = pointer.unwrap_or([w / 2., h / 2.]);
    let abs_x = d.pdf_scroll[0] + x;
    let abs_y = d.pdf_scroll[1] + y;
    let idx = if old_cols >= 2 && pointer.is_none()
        && old.get(d.page).is_some_and(|&(top, height)| {
            top < d.pdf_scroll[1] + h && top + height > d.pdf_scroll[1]
        })
    {
        d.page
    } else if old_cols >= 2 {
        let extra = GRID_LABEL_GAP + GRID_LABEL_H;
        let row_first = old
            .partition_point(|&(top, height)| top + height + extra < abs_y)
            .min(old.len() - 1);
        let row_start = (row_first / old_cols) * old_cols;
        let row_end = (row_start + old_cols).min(old.len());
        let stride = (old_cell_w + GRID_GAP).max(1.0);
        let col = (((abs_x - old_grid_left) / stride).floor() as isize)
            .clamp(0, (row_end - row_start).saturating_sub(1) as isize) as usize;
        row_start + col
    } else if d.pdf_fit_mode == PdfFitMode::Page {
        ((abs_y / h.max(1.)) as usize).min(total - 1)
    } else {
        old.partition_point(|&(top, height)| top + height < abs_y)
            .min(old.len() - 1)
    };
    let (n, r) = d.data.pages[idx];
    let (pw, ph) = page_dimensions(d, n, r, w, h);
    let ratio = page_ratio(d, n, r);
    let fit_w = fit_page_width(ratio, w, h);
    let zooming_out = factor < 1.;
    if !continuous || (old_cols == 1 && !zooming_out) {
        d.pdf_grid.pinch = PinchStep::default();
    }

    // Stop on the exact, centered page even if one wheel step crosses it.
    if old_cols == 1 && zooming_out && pw > fit_w + 0.01 && pw * factor <= fit_w + 0.01 {
        if continuous {
            d.pdf_grid.pinch.pause(tx.clock());
        }
        d.page = idx;
        fit(s, PdfFitMode::Page, tx);
        return;
    }

    if old_cols >= 2 || (total >= 2 && zooming_out && pw <= fit_w + 0.01) {
        if continuous && !d.pdf_grid.pinch.ready(tx.clock(), factor) {
            tx.live_only();
            return;
        }
        let mut target_cols = next_arrange_count(old_cols, max_cols, !zooming_out);
        // Actual size or a restored zoom may already be smaller than two-up.
        while zooming_out && target_cols < max_cols
            && grid_page_width(ratio, w, h, target_cols) >= pw
        {
            target_cols = next_arrange_count(target_cols, max_cols, false);
        }
        if target_cols == old_cols {
            tx.live_only();
            return;
        }
        if target_cols == 1 {
            // Zoom walks back through Fit Page. The grid button and clicks
            // instead restore the exact reading mode saved before browsing.
            d.pdf_grid.back = None;
            exit_grid_to_page(s, Some(idx), true, tx);
            return;
        }
        let before = capture_layout_snapshot(d, w, h, tx.clock());
        if old_cols == 1 {
            save_grid_back(d);
        }
        if d.pdf_grid.selected.len() <= 1 {
            d.pdf_grid.selected = BTreeSet::from([idx]);
            d.pdf_grid.anchor = Some(idx);
        }
        d.pdf_grid.confirm_delete = false;
        d.pdf_fit_mode = PdfFitMode::Grid(target_cols);
        d.page = idx;
        d.pdf_anchor_page = idx;
        d.pdf_anchor_frac = 0.;
        d.pdf_pending_scroll = None;
        d.pdf_page_input = TextEdit::new((idx + 1).to_string());
        let new = page_top_offsets(d, w, h);
        let (row_top, row_h) = new[idx];
        let top = (row_top + row_h * 0.5 - y).max(0.0);
        let id = d.id;
        start_grid_flip(d, &before, [0.0, top], w, h, tx);
        s.schedule_pdf_pages(id, w);
        return;
    }

    clear_grid_flip(Some(d.id));
    let nat_w = natural_width(page_size(d, n), r).max(1.);
    let z = (pw / nat_w * factor).clamp(0.1, 8.);
    let dx = (abs_x - stack_width(d) / 2.) / pw.max(1.0);
    let dy = (abs_y - old[idx].0) / ph.max(1.0);
    d.pdf_fit_mode = PdfFitMode::Custom(z);
    let new = page_top_offsets(d, w, h);
    let (nw, nh) = page_dimensions(d, n, r, w, h);
    let left = (stack_width(d) / 2. + dx * nw - x).clamp(0., (stack_width(d) - w).max(0.));
    let top = (new[idx].0 + dy * nh - y).max(0.);
    d.pdf_scroll = [left, top];
    tx.scroll_to_instant(format!("pdf-read-scroll-{}", d.id), left, top);
    tx.instant();
    let id = d.id;
    s.schedule_pdf_pages(id, w);
}

fn toggle_grid(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    if d.data.pages.len() < 2 {
        return;
    }
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    if grid_columns(d) >= 2 {
        exit_grid_to_page(s, None, true, tx);
        return;
    }
    let before = capture_layout_snapshot(d, w, h, tx.clock());
    save_grid_back(d);
    let target_cols = 4.min(max_grid_cols(d.data.pages.len())).max(2);
    let page = d.page.min(d.data.pages.len() - 1);
    d.pdf_fit_mode = PdfFitMode::Grid(target_cols);
    d.page = page;
    d.pdf_anchor_page = page;
    d.pdf_anchor_frac = 0.0;
    d.pdf_pending_scroll = None;
    d.pdf_page_input = TextEdit::new((page + 1).to_string());
    let offsets = page_top_offsets(d, w, h);
    let y = offsets
        .get(page)
        .map(|&(top, ph)| (top - ((h - ph) * 0.5).max(STACK_PAD_Y)).max(0.0))
        .unwrap_or(0.0);
    let id = d.id;
    start_grid_flip(d, &before, [0.0, y], w, h, tx);
    s.schedule_pdf_pages(id, w);
}
fn zoom(s: &mut State, factor: f32, tx: &mut Tx) {
    zoom_at(s, factor, None, false, tx);
}
fn rotate(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    d.pdf_rotation = (d.pdf_rotation + 1) % 4;
    prepare_opening_page(&mut d.data, 1);
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    restore_pdf_anchor(s, w, h, tx);
}
fn rotate_ccw(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    d.pdf_rotation = (d.pdf_rotation + 3) % 4;
    prepare_opening_page(&mut d.data, 3);
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    restore_pdf_anchor(s, w, h, tx);
}
fn reflow(s: &mut State) {
    if let Some(d) = s.doc_mut() {
        d.pdf_resume = Some((d.pdf_anchor_page, d.pdf_anchor_frac));
        d.pdf_reflow_progress = None;
        d.pdf_mode = if d.pdf_mode == PdfViewMode::Read {
            PdfViewMode::Reflow
        } else {
            PdfViewMode::Read
        };
        if d.pdf_mode == PdfViewMode::Reflow {
            let id = d.id;
            s.index_pdf(id);
        }
    }
}
fn page_label(d: &Doc, idx: usize) -> Option<&str> {
    let &(orig, _) = d.data.pages.get(idx)?;
    d.pdf_meta
        .page_labels
        .get(orig as usize - 1)
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

fn page_target(d: &Doc, input: &str) -> Option<usize> {
    let input = input.trim();
    // A physical number is unambiguous even when several sections restart at 1.
    if let Ok(n) = input.parse::<usize>()
        && (1..=d.data.pages.len()).contains(&n)
    {
        return Some(n - 1);
    }
    (0..d.data.pages.len())
        .find(|&idx| page_label(d, idx).is_some_and(|s| s.eq_ignore_ascii_case(input)))
}

fn follow_link(s: &mut State, orig: u32, index: usize, tx: &mut Tx) {
    let Some(d) = s.doc() else { return };
    let Some(ann) = d
        .pdf_annots
        .as_ref()
        .filter(|a| a.tool == crate::pdf_annot::AnnotTool::Select)
    else {
        return;
    };
    let Some(link) = ann.links.get(&orig).and_then(|v| v.get(index)) else {
        return;
    };
    match &link.target {
        pdf::links::Target::Page(n) => {
            if let Some(idx) = d.data.pages.iter().position(|(p, _)| p == n) {
                jump(s, idx, tx);
            }
        }
        pdf::links::Target::Url(url) => {
            let _ = tx.open_url(url);
        }
    }
}

fn jump(s: &mut State, n: usize, tx: &mut Tx) {
    let Some(d) = s.doc() else { return };
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    scroll_to_page(s, n, w, h, tx);
}

fn grid_mounted_range(
    offsets: &[(f32, f32)],
    cols: usize,
    scroll_y: f32,
    stage_h: f32,
) -> (usize, usize) {
    let total = offsets.len();
    if total == 0 {
        return (0, 0);
    }
    let sy = scroll_y.max(0.0);
    let vh = stage_h.max(1.0);
    let extra = GRID_LABEL_GAP + GRID_LABEL_H;
    let row_step = offsets
        .first()
        .map(|&(_, h)| h + grid_row_step_extra())
        .unwrap_or(180.0);
    let pad = (vh * GRID_OVERSCAN_FACTOR).max(row_step * 1.25);
    let first_page = offsets
        .partition_point(|&(top, h)| top + h + extra < sy - pad)
        .min(total.saturating_sub(1));
    let last_page = offsets
        .partition_point(|&(top, _)| top <= sy + vh + pad)
        .min(total);
    let first_row = first_page / cols;
    let end_row = last_page.div_ceil(cols).min(total.div_ceil(cols));
    (first_row * cols, (end_row * cols).min(total))
}

pub fn render_order(d: &Doc, width: f32) -> Vec<usize> {
    let offsets = page_top_offsets(d, width, d.pdf_height);
    if offsets.is_empty() {
        return Vec::new();
    }
    let cols = grid_columns(d);
    if cols >= 2 {
        let sy = d.pdf_scroll[1].max(0.0);
        let vh = d.pdf_height.max(1.0);
        let extra = GRID_LABEL_GAP + GRID_LABEL_H;
        // Prioritize strictly visible cards first, then the exact overscan range mounted by
        // `read_stage` so no card ever mounts without already being queued.
        let vis_first = offsets.partition_point(|&(top, h)| top + h + extra < sy);
        let vis_last = offsets.partition_point(|&(top, _)| top <= sy + vh);
        let (first, last) = grid_mounted_range(&offsets, cols, sy, vh);
        let mut order = Vec::with_capacity(last.saturating_sub(first));
        order.extend(vis_first..vis_last);
        order.extend(vis_last..last);
        order.extend((first..vis_first).rev());
        if order.is_empty() {
            order.push(d.page.min(offsets.len() - 1));
        }
        return order;
    }
    let center = d.page.min(offsets.len() - 1);
    let y = offsets[center].0;
    let start = offsets.partition_point(|&(top, h)| top + h < y - d.pdf_height * 0.4);
    let end = offsets.partition_point(|&(top, _)| top < y + offsets[center].1 + d.pdf_height * 0.7);
    let mut order = vec![center];
    for distance in 1..=(center - start).max(end - center) + 3 {
        let before = center.checked_sub(distance);
        let after = (center + distance < offsets.len()).then_some(center + distance);
        let pair = if d.backwards {
            [before, after]
        } else {
            [after, before]
        };
        for (i, idx) in pair.into_iter().enumerate() {
            if let Some(idx) = idx
                && ((start..end).contains(&idx) || distance <= if i == 0 { 3 } else { 1 })
            {
                order.push(idx);
            }
        }
    }
    order
}
pub fn key(s: &mut State, key: &rune::Key, mods: rune::Mods, tx: &mut Tx) -> bool {
    use rune::Key;
    let Some(d) = s
        .doc()
        .filter(|d| d.kind() == Kind::Pdf && !d.loading && !d.data.pages.is_empty())
    else {
        return false;
    };
    let page = d.page;
    let id = d.id;
    match key {
        Key::Tab if s.fullscreen.get() && !s.pdf_toolbar.visible(d) => {
            let first = if d.pdf_mode == PdfViewMode::Read {
                "pdf-sidebar-toggle"
            } else if d.pdf_reflow_size > 11. {
                "ref-minus"
            } else {
                "ref-plus"
            };
            s.pdf_toolbar.show_for(TOOLBAR_GRACE, tx);
            tx.focus(if mods.shift { "pdf-full" } else { first }, true);
        }
        Key::Text(c) if c == "f" => toggle_fullscreen(s, tx),
        Key::Text(c) if c == "t" => reflow(s),
        Key::Home if d.pdf_mode == PdfViewMode::Reflow => {
            tx.scroll_to_y(format!("pdf-reflow-scroll-{id}"), 0.);
        }
        Key::End if d.pdf_mode == PdfViewMode::Reflow => {
            tx.scroll_to_bottom(format!("pdf-reflow-scroll-{id}"));
        }
        _ if d.pdf_mode == PdfViewMode::Reflow => return false,
        Key::Command('g') => {
            let d = s.doc_mut().unwrap();
            d.pdf_jump_edit = true;
            d.pdf_page_input = TextEdit::new((d.page + 1).to_string());
            tx.focus("pdf-page-input", true);
            d.pdf_page_input
                .set_selection(0, d.pdf_page_input.text.len());
        }
        Key::PageUp | Key::Left => jump(s, page.saturating_sub(1), tx),
        Key::PageDown | Key::Right => jump(s, page + 1, tx),
        Key::Home => jump(s, 0, tx),
        Key::End => jump(s, d.data.pages.len() - 1, tx),
        Key::Command('0') => fit(s, PdfFitMode::Width, tx),
        Key::Command('1') => fit(s, PdfFitMode::Custom(1.), tx),
        Key::Command('+' | '=') => zoom(s, 1.2, tx),
        Key::Command('-') => zoom(s, 1. / 1.2, tx),
        Key::Text(c) => match c.as_str() {
            "0" => fit(s, PdfFitMode::Width, tx),
            "1" => fit(s, PdfFitMode::Page, tx),
            "+" | "=" => zoom(s, 1.2, tx),
            "-" => zoom(s, 1. / 1.2, tx),
            " " => tx.scroll_page(
                format!("pdf-read-scroll-{id}"),
                if mods.shift { -1 } else { 1 },
            ),
            "R" => rotate_ccw(s, tx),
            "r" if mods.shift => rotate_ccw(s, tx),
            "r" => rotate(s, tx),
            _ => return false,
        },
        _ => return false,
    }
    true
}
fn page_step(button: El, target: Option<usize>) -> El {
    if let Some(page) = target {
        button.on_press(move |s: &mut State, tx: &mut Tx| jump(s, page, tx))
    } else {
        button
            .disabled(true)
            .cursor(Cursor::Default)
            .hover(Color::TRANSPARENT)
            .opacity(0.36)
    }
}

fn finish_toolbar_edit(s: &mut State, tx: &mut Tx, trigger: &'static str) {
    if s.fullscreen.get() {
        // Returning focus to the trigger would keep the auto-hide bar active.
        tx.blur();
        s.pdf_toolbar.keyboard = false;
        s.pdf_toolbar.show_for(TOOLBAR_GRACE, tx);
    } else {
        tx.focus(trigger, false);
    }
}

fn close_find(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut() {
        d.find_open = false;
        set_results_open(d.id, false);
    }
    finish_toolbar_edit(s, tx, "pdf-search");
}

fn find_tools(
    d: &Doc,
    t: &Theme,
    ic: &crate::icons::Icons,
    w: f32,
    h: f32,
    width: f32,
    results: &pdf::SearchResults,
    active: usize,
) -> El {
    let empty = d.find_input.text.trim().is_empty();
    let count = results.hits.len();
    let status = if !empty && count == 0 && d.pdf_indexing {
        "Indexing…".into()
    } else if !empty && count == 0 && d.pdf_texts.is_empty() && d.pdf_runs.is_empty() {
        "No text".into()
    } else {
        match_counter_text(empty, active, count, results.truncated)
    };
    // Keep the input and controls fixed while results stream in. Replacing the
    // toolbar actions avoids rescaling or nudging the page while typing.
    let mut tools = row()
        .key("pdf-find-wrap")
        .on_escape(close_find)
        .w(width)
        .center_y()
        .gap(2.)
        .child(
            row()
                .grow(1.)
                .h(32.)
                .px(10.)
                .gap(8.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .child(t.icon(&ic.search, 16., t.soft))
                .child(
                    text_input(&d.find_input, sans(14., 400.).lh(20.))
                        .key("pdf-find-input")
                        .single_line()
                        .label("Search PDF text")
                        .placeholder("Find in document", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit(|s: &mut State| &mut s.doc_mut().unwrap().find_input)
                        .on_input_change(move |s: &mut State, tx: &mut Tx| {
                            let Some(d) = s.doc() else { return };
                            let (_, results, _) = current_find_results(d);
                            let i = results.hits.partition_point(|hit| hit.page_idx < d.page);
                            let target = if i == results.hits.len() { 0 } else { i };
                            navigate_find(s, None, Some(target), w, h, tx);
                        })
                        .on_key_preview(move |s: &mut State, ev, tx| {
                            let delta = match ev.key {
                                rune::Key::Enter if ev.mods.shift => -1,
                                rune::Key::Up => -1,
                                rune::Key::Down => 1,
                                _ => return false,
                            };
                            navigate_find(s, Some(delta), None, w, h, tx);
                            true
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| {
                            navigate_find(s, Some(1), None, w, h, tx);
                        }),
                )
                .child(t.number(status, t.soft).key("pdf-find-count")),
        );
    for (key, help, icon, delta) in [
        (
            "pdf-find-prev",
            "Previous match (Shift+Enter)",
            &ic.chevron_left,
            -1,
        ),
        ("pdf-find-next", "Next match (Enter)", &ic.chevron_right, 1),
    ] {
        tools = tools.child(
            t.icon_btn(key, help, icon, false)
                .disabled(count == 0)
                .opacity(if count > 0 { 1. } else { 0.35 })
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    navigate_find(s, Some(delta), None, w, h, tx);
                    tx.focus("pdf-find-input", false);
                }),
        );
    }
    tools
        .child(
            t.icon_btn("pdf-results", "Show matching passages", &ic.outline, false)
                .disabled(count == 0)
                .opacity(if count > 0 { 1. } else { 0.35 })
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(d) = s.doc() {
                        set_results_open(d.id, true);
                        let (_, _, active) = current_find_results(d);
                        tx.focus(format!("phit-{active}"), true);
                    }
                }),
        )
        .child(
            t.icon_btn("pdf-find-close", "Close search (Esc)", &ic.x, false)
                .on_press(close_find),
        )
}

fn set_results_open(id: u64, open: bool) {
    PDF_FIND_CACHE.with(|cache| cache.borrow_mut().doc_state_mut(id).results_open = open);
}

// Only style the few visible snippets. Use the same Unicode mapping as
// document search, since lowercasing can change a character's byte length.
fn snippet_matches(snippet: &str, query: &str, t: &Theme) -> Vec<rune::Span> {
    if query.is_empty() {
        return Vec::new();
    }
    let (folded, bytes) = pdf::fold_with_orig_offsets(snippet);
    folded
        .match_indices(query)
        .filter_map(|(i, matched)| {
            let start = bytes[i];
            // Cover a complete source character even for a partial fold (İ → i).
            let last = bytes[i + matched.len() - 1];
            let end = last + snippet[last..].chars().next()?.len_utf8();
            Some(rune::Span::new(start, end).weight(600.).color(t.accent))
        })
        .collect()
}

fn results_menu(
    d: &Doc,
    t: &Theme,
    hits: &[pdf::SearchHit],
    active: usize,
    [left, top, menu_w]: [f32; 3],
    height: f32,
    w: f32,
    h: f32,
) -> El {
    let id = d.id;
    let query = d.find_input.text.trim().to_lowercase();
    let (start, end) = hit_window(hits.len(), active, MAX_VISIBLE_HITS);
    let visible_rows = ((height - top - 32.) / 36.).floor().clamp(3., 12.);
    let mut list = col()
        .w_full()
        .max_h(visible_rows * 36. + 8.)
        .padding(4.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(4.);
    let item = |idx: usize, label: String| {
        row()
            .key(format!("phit-{idx}"))
            .role("button")
            .label(label)
            .focusable(true)
            .checked(idx == active)
            .w_full()
            .h(36.)
            .gap(10.)
            .px(10.)
            .center_y()
            .radius(6.)
            .fill(if idx == active {
                t.active_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(t.hover)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                set_results_open(id, false);
                navigate_find(s, None, Some(idx), w, h, tx);
                tx.focus("pdf-find-input", false);
            })
    };
    if start > 0 {
        list = list.child(item(start - 1, "Earlier results".into()).child(t.label(
            "Earlier results",
            13.,
            500.,
            t.muted,
        )));
    }
    for (idx, hit) in hits.iter().enumerate().take(end).skip(start) {
        list = list.child(
            item(idx, format!("Page {}, {}", hit.page_num, hit.snippet))
                .child(
                    t.number(
                        hit.page_num.to_string(),
                        if idx == active { t.accent } else { t.soft },
                    )
                    .w(34.),
                )
                .child(
                    t.label(
                        hit.snippet.clone(),
                        13.,
                        400.,
                        if idx == active { t.ink } else { t.muted },
                    )
                    .spans(snippet_matches(&hit.snippet, &query, t))
                    .grow(1.)
                    .truncate_fade(),
                )
                .help(&hit.snippet),
        );
    }
    if end < hits.len() {
        list = list.child(item(end, "Later results".into()).child(t.label(
            "Later results",
            13.,
            500.,
            t.muted,
        )));
    }
    crate::ui::floating(col())
        .key("pdf-search-hits")
        .absolute(left, top)
        .w(menu_w)
        .padding(2.)
        .radius(10.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(6., 24., color("#00000035"))
        .modal(true, move |_: &mut State| set_results_open(id, false))
        .focus_return("pdf-find-input")
        .label("Matching passages")
        .child(list)
}

const TOOLBAR_EXIT: f32 = 0.17;
const TOOLBAR_GRACE: f64 = 0.38;

#[derive(Default, Clone, Copy)]
enum ToolbarPhase {
    #[default]
    Hidden,
    Approaching(f64),
    Hovered,
    ShownUntil(f64),
    Retracting(f64),
}

#[derive(Default)]
pub(super) struct FullscreenToolbar {
    phase: ToolbarPhase,
    keyboard: bool,
}

impl FullscreenToolbar {
    fn visible(&self, d: &Doc) -> bool {
        matches!(self.phase, ToolbarPhase::Hovered | ToolbarPhase::ShownUntil(_))
            || self.keyboard
            || d.find_open
            || d.pdf_jump_edit
    }

    fn set(&mut self, phase: ToolbarPhase, tx: &mut Tx) {
        self.phase = phase;
        match phase {
            ToolbarPhase::Approaching(at)
            | ToolbarPhase::ShownUntil(at)
            | ToolbarPhase::Retracting(at) => {
                tx.wake_at_key(TOOLBAR_WAKE, at);
            }
            _ => tx.cancel_wake(TOOLBAR_WAKE),
        }
        tx.animated();
    }

    fn show_for(&mut self, seconds: f64, tx: &mut Tx) {
        if !matches!(self.phase, ToolbarPhase::Hovered) {
            self.set(ToolbarPhase::ShownUntil(tx.clock() + seconds), tx);
        }
    }

    fn hover(&mut self, over: bool, visible: bool, tx: &mut Tx) {
        use ToolbarPhase::*;
        match (over, self.phase) {
            (true, Hidden) if !visible => self.set(Approaching(tx.clock() + 0.075), tx),
            (true, _) => self.set(Hovered, tx),
            (false, Approaching(_)) => self.set(Hidden, tx),
            (false, Hovered) => self.set(ShownUntil(tx.clock() + TOOLBAR_GRACE), tx),
            _ => {}
        }
    }

    fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        use ToolbarPhase::*;
        let next = match self.phase {
            Approaching(at) if now >= at => Hovered,
            ShownUntil(at) if now >= at => Retracting(now + f64::from(TOOLBAR_EXIT)),
            Retracting(at) if now >= at => Hidden,
            _ => return false,
        };
        self.set(next, tx);
        true
    }
}

fn fullscreen_header(toolbar: El, width: f32, visible: bool, retracting: bool) -> El {
    // Let a returning pointer catch the slide. The extra hover margin below the
    // controls tolerates small overshoots without swallowing document clicks.
    let height = if visible || retracting { TOOLBAR_H + 6. } else { PAGE_GAP };
    let edge = row()
        .key("pdf-toolbar-edge")
        .absolute(0., 0.)
        .size(width, height)
        .keeps_text_selection()
        .wheel_passes_below()
        .on_mount(|s: &mut State, tx| s.pdf_toolbar.show_for(1.2, tx))
        .on_unmount(|s: &mut State, tx| {
            tx.cancel_wake(TOOLBAR_WAKE);
            s.pdf_toolbar = FullscreenToolbar::default();
        })
        .on_hover_change(move |s: &mut State, over, tx| s.pdf_toolbar.hover(over, visible, tx))
        .on_focus_within_change(|s: &mut State, focused, tx| {
            let keyboard = focused && tx.focus_visible();
            if keyboard != s.pdf_toolbar.keyboard {
                s.pdf_toolbar.keyboard = keyboard;
                s.pdf_toolbar.show_for(TOOLBAR_GRACE, tx);
            }
        });
    if visible || retracting {
        // Keep the same controls mounted during exit so a reversal retargets
        // the current offset instead of replaying the entrance from offscreen.
        let enter = Curve::tween(0.20, rune::Easing::cubic(0.18, 0.85, 0.28, 1.));
        let exit = Curve::tween(TOOLBAR_EXIT, rune::Easing::cubic(0.42, 0., 0.65, 1.));
        edge.child(
            toolbar
                .keeps_text_selection()
                .on_press(|s: &mut State, tx: &mut Tx| s.pdf_toolbar.show_for(TOOLBAR_GRACE, tx))
                .wheel_passes_below()
                .animated_changes()
                .offset(0., if visible { 0. } else { -TOOLBAR_H })
                .offset_motion(if visible { enter } else { exit })
                .transition(rune::Transition::asymmetric(
                    rune::Transition::offset(0., -TOOLBAR_H),
                    rune::Transition::identity(),
                ))
                .transition_motion(enter, Curve::Instant),
        )
    } else {
        // Hitting the screen edge is deliberate. Only require a short dwell
        // when skimming the wider strip, and cancel it on a quick pass.
        edge.child(
            el().key("pdf-toolbar-trigger")
                .size(width, 3.)
                .keeps_text_selection()
                .wheel_passes_below()
                .on_hover_change(|s: &mut State, over, tx| {
                    if over {
                        s.pdf_toolbar.set(ToolbarPhase::Hovered, tx);
                    }
                })
                .on_press(|s: &mut State, tx: &mut Tx| s.pdf_toolbar.show_for(TOOLBAR_GRACE, tx)),
        )
    }
}

pub fn reader(s: &State, d: &Doc, t: &Theme, width: f32, height: f32, fullscreen: bool) -> El {
    let ic = &s.icons;

    let reading = d.pdf_mode == PdfViewMode::Read;
    let show_sidebar = d.pdf_sidebar_open && reading;
    let sidebar_target = if show_sidebar {
        sidebar_width(d.pdf_side_tab)
    } else {
        0.0
    };

    let (find_results, active_hit_idx) = if d.find_open {
        let (_, res, active) = current_find_results(d);
        (Some(res), active)
    } else {
        (None, 0)
    };
    let hits: &[pdf::SearchHit] = find_results
        .as_ref()
        .map(|r| r.hits.as_slice())
        .unwrap_or(&[]);
    let avail_w = width - sidebar_target;
    let show_toolbar = !fullscreen || s.pdf_toolbar.visible(d);
    let toolbar_h = if fullscreen { 0. } else { TOOLBAR_H };
    let avail_h = height - toolbar_h;
    let palette = d.pdf_annots.as_ref().filter(|a| reading && a.toolbar_open);
    let top_docked = palette.is_some_and(|a| a.bar_dock == crate::pdf_annot::DockEdge::Top);
    // Keep the drawing palette pinned, even during a toolbar transition or drag.
    let palette_inset = if fullscreen { TOOLBAR_H } else { 0. };
    let total = d.data.pages.len();
    let physical = (d.page + 1).to_string();
    let logical = page_label(d, d.page).filter(|s| *s != physical);
    let counter_w = 28.
        + 16. * total.to_string().len() as f32
        + logical.map_or(0., |s| (24. + s.chars().count() as f32 * 8.).min(88.));
    let zoom_label = format!("{:.0}%", scale(d, avail_w, avail_h) * 100.);
    let page_jump = if d.pdf_jump_edit {
        row()
            .w(counter_w)
            .h(32.)
            .center()
            .gap(4.)
            .child(
                text_input(
                    &d.pdf_page_input,
                    sans(13., 500.).features("'tnum' 1").lh(18.),
                )
                .key("pdf-page-input")
                .single_line()
                .label("Page number")
                .placeholder((d.page + 1).to_string(), t.soft)
                .w(counter_w * 0.5)
                .h(26.)
                .px(6.)
                .py(4.)
                .radius(5.)
                .fill(t.field)
                .border(1., t.accent)
                .color(t.ink)
                .on_edit(|s: &mut State| &mut s.doc_mut().unwrap().pdf_page_input)
                .on_focus_change(|s: &mut State, focused, _| {
                    if !focused && let Some(d) = s.doc_mut() {
                        d.pdf_jump_edit = false;
                    }
                })
                .on_escape(|s: &mut State, tx| {
                    if let Some(d) = s.doc_mut() {
                        d.pdf_jump_edit = false;
                    }
                    finish_toolbar_edit(s, tx, "pdf-page-jump");
                })
                .on_submit(move |s: &mut State, tx: &mut Tx| {
                    let Some(d) = s.doc_mut() else { return };
                    d.pdf_jump_edit = false;
                    let target = page_target(d, &d.pdf_page_input.text);
                    finish_toolbar_edit(s, tx, "pdf-page-jump");
                    if let Some(idx) = target {
                        scroll_to_page(s, idx, avail_w, avail_h, tx);
                    }
                }),
            )
            .child(t.label("/", 13., 400., t.soft))
            .child(t.number(total.to_string(), t.soft))
    } else {
        row()
            .key("pdf-page-jump")
            .role("button")
            .focusable(true)
            .label(format!("Page {} of {total}", d.page + 1))
            .help("Go to page (Ctrl+G)")
            .keeps_text_selection()
            .cursor(Cursor::Pointer)
            .h(32.)
            .w(counter_w)
            .px(6.)
            .center()
            .radius(6.)
            .hover(t.hover)
            .gap(4.)
            .press(t.line)
            .press_motion(ease(0.09), ease(0.16))
            .press_scale(0.97)
            .child(
                t.number(
                    logical.map_or_else(|| physical.clone(), |s| format!("{s}  ·  {physical}")),
                    t.ink,
                )
                .max_w(counter_w - 22. - total.to_string().len() as f32 * 8.)
                .truncate_middle(),
            )
            .child(t.label("/", 13., 400., t.soft))
            .child(t.number(total.to_string(), t.soft))
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Some(d) = s.doc_mut() {
                    d.pdf_jump_edit = true;
                    d.pdf_page_input = TextEdit::new((d.page + 1).to_string());
                    tx.focus("pdf-page-input", true);
                    d.pdf_page_input
                        .set_selection(0, d.pdf_page_input.text.len());
                }
            })
    };

    let wide_toolbar = width >= 780.;
    let side_gap = if width >= 820. { 6. } else { 3. };
    let mut toolbar = row()
        .key("pdf-toolbar")
        .w_full()
        .h(TOOLBAR_H)
        .px(10.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line);
    let find_width = (width - 272.).min(428.);
    let mut right_group = row().key("pdf-actions").center_y().gap(side_gap);
    if let Some(results) = &find_results {
        right_group = find_tools(
            d,
            t,
            ic,
            avail_w,
            avail_h,
            find_width,
            results,
            active_hit_idx,
        );
    } else {
        right_group = right_group
            .child(
                t.icon_btn("pdf-reflow", "Text reflow (T)", &ic.unwrap, !reading)
                    .on_press(reflow),
            )
            .child(
                t.icon_btn("pdf-search", "Find (Ctrl+F)", &ic.search, false)
                    .on_press(crate::open_find),
            )
            .child(
                t.icon_btn(
                    "pdf-full",
                    if fullscreen { "Exit fullscreen (F)" } else { "Fullscreen (F)" },
                    if fullscreen { &ic.minimize } else { &ic.maximize },
                    false,
                )
                .on_press(toggle_fullscreen),
            );
    }
    if reading {
        let page = d.page;
        let left_group = row()
            .key("pdf-page-actions")
            .center_y()
            .gap(side_gap)
            .child(
                t.icon_btn(
                    "pdf-sidebar-toggle",
                    "Pages and outline",
                    &ic.sidebar,
                    show_sidebar,
                )
                .on_press(|s: &mut State| {
                    if let Some(d) = s.doc_mut() {
                        d.pdf_resume = Some((d.pdf_anchor_page, d.pdf_anchor_frac));
                        d.pdf_sidebar_open = !d.pdf_sidebar_open;
                    }
                }),
            )
            .child(row().w(10.).center().child(t.vdivider(16.)))
            .child(page_step(
                t.icon_btn("pdf-prev", "Previous page (PgUp)", &ic.chevron_left, false),
                page.checked_sub(1),
            ))
            .child(page_jump)
            .child(page_step(
                t.icon_btn("pdf-next", "Next page (PgDn)", &ic.chevron_right, false),
                (page + 1 < total).then_some(page + 1),
            ));
        let zoom_group = row()
            .center_y()
            .gap(2.)
            .child(
                t.icon_btn("pdf-minus", "Zoom out (−)", &ic.minus, false)
                    .size(32., 30.)
                    .on_press(|s: &mut State, tx: &mut Tx| zoom(s, 1. / 1.2, tx)),
            )
            .child(
                row()
                    .key("pdf-scale")
                    .size(48., 28.)
                    .label(format!("Zoom {zoom_label}. Reset to actual size"))
                    .keeps_text_selection()
                    .press(t.line)
                    .press_motion(ease(0.09), ease(0.16))
                    .focusable(true)
                    .press_scale(0.97)
                    .center()
                    .radius(6.)
                    .hover(t.hover)
                    .cursor(Cursor::Pointer)
                    .help(if s.docs.len() == 1 {
                        "Actual size (Ctrl+1)"
                    } else {
                        "Actual size"
                    })
                    .role("button")
                    .on_press(|s: &mut State, tx: &mut Tx| fit(s, PdfFitMode::Custom(1.), tx))
                    .child(t.number(zoom_label, t.ink)),
            )
            .child(
                t.icon_btn("pdf-plus", "Zoom in (+)", &ic.plus, false)
                    .size(32., 30.)
                    .on_press(|s: &mut State, tx: &mut Tx| zoom(s, 1.2, tx)),
            );
        let in_grid = grid_columns(d) >= 2;
        let mut fit_segment = t
            .segmented_track()
            .child(
                t.segmented_icon_btn(
                    "pdf-fit",
                    "Fit page (1)",
                    &ic.fit_page,
                    d.pdf_fit_mode == PdfFitMode::Page,
                )
                .on_press(|s: &mut State, tx: &mut Tx| fit(s, PdfFitMode::Page, tx)),
            )
            .child(
                t.segmented_icon_btn(
                    "pdf-width",
                    "Fit width (0)",
                    &ic.swap,
                    d.pdf_fit_mode == PdfFitMode::Width,
                )
                .on_press(|s: &mut State, tx: &mut Tx| fit(s, PdfFitMode::Width, tx)),
            );
        if total >= 2 {
            fit_segment = fit_segment.child(
                t.segmented_icon_btn(
                    "pdf-grid",
                    if in_grid {
                        "Exit page grid"
                    } else {
                        "Page grid overview"
                    },
                    &ic.grid,
                    in_grid,
                )
                .on_press(toggle_grid),
            );
        }
        let center_group = row()
            .key("pdf-scale-actions")
            .center_y()
            .gap(10.)
            .child(zoom_group)
            .child(t.vdivider(16.))
            .child(fit_segment);
        if !d.find_open {
            let view_actions = row()
                .key("pdf-view-actions")
                .center_y()
                .gap(side_gap);
            right_group = view_actions
                .child(
                    t.icon_btn(
                        "pdf-annotate",
                        "Annotate & highlight (A)",
                        &ic.pen,
                        palette.is_some(),
                    )
                    .on_press(crate::pdf_annot::ui::toggle_toolbar),
                )
                .child(
                    t.icon_btn("pdf-rotate", "Rotate clockwise (R)", &ic.rotate_cw, false)
                        .on_press(rotate),
                )
                .child(right_group);
        }
        if d.find_open {
            toolbar = toolbar
                .child(left_group)
                .child(el().key("search-space").grow(1.));
            if width >= 932. {
                toolbar = toolbar
                    .child(center_group)
                    .child(el().key("search-gap").grow(1.));
            }
            toolbar = toolbar.child(right_group);
        } else if wide_toolbar {
            toolbar = toolbar
                .child(row().key("pdf-left").grow(1.).center_y().child(left_group))
                .child(center_group)
                .child(
                    row()
                        .key("pdf-right")
                        .grow(1.)
                        .center_y()
                        .child(el().grow(1.))
                        .child(right_group),
                );
        } else {
            toolbar = toolbar
                .gap(side_gap)
                .child(left_group)
                .child(el().key("pdf-left-gap").grow(1.))
                .child(center_group)
                .child(el().key("pdf-right-gap").grow(1.))
                .child(right_group);
        }
    } else {
        toolbar = toolbar
            .child(
                t.label(
                    format!(
                        "Text view  ·  {total} {}",
                        if total == 1 { "page" } else { "pages" }
                    ),
                    13.,
                    500.,
                    t.muted,
                )
                .key("reflow-title")
                .pl(6.),
            )
            .child(el().key("reflow-left-gap").grow(1.));
        if !d.find_open {
            toolbar = toolbar
                .child(reflow_controls(d, t, ic).key("reflow-controls"))
                .child(el().key("reflow-right-gap").grow(1.));
        }
        toolbar = toolbar.child(right_group);
    }
    // --- Main Stage ---
    let stage = match d.pdf_mode {
        PdfViewMode::Read => read_stage(d, t, ic, avail_w, avail_h, hits, active_hit_idx)
            .on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
                let Some(d) = s.doc_mut() else { return };
                let id = d.id;
                let target = (d.pdf_resume.is_none() && viewport_changed(d, w, h))
                    .then(|| resized_offset(d, w, h));
                if viewport_changed(d, w, h) {
                    clear_grid_flip(Some(id));
                }
                d.pdf_scale = tx.scale();
                d.pdf_height = h;
                d.pdf_last_stage_w = w;
                if let Some((page, fraction)) = d.pdf_resume.take() {
                    d.pdf_anchor_page = page.min(d.data.pages.len().saturating_sub(1));
                    d.pdf_anchor_frac = fraction;
                    restore_pdf_anchor(s, w, h, tx);
                } else {
                    if let Some([x, y]) = target {
                        d.pdf_scroll = [x, y];
                        tx.scroll_to_instant(&format!("pdf-read-scroll-{id}"), x, y);
                    }
                    s.schedule_pdf_pages(id, w);
                }
                tx.live_only();
            }),
        PdfViewMode::Reflow => {
            let id = d.id;
            reflow_stage(d, t, hits, active_hit_idx)
                .on_mount(move |s: &mut State, _tx| s.index_pdf(id))
        }
    };

    // Keep closed panels out of the layout and raster queue. A width animation
    // would request a different page resolution on every intermediate frame.
    let mut body_row = row().key("pdf-body").w_full().grow(1.);
    if show_sidebar {
        let inset = if fullscreen && show_toolbar { TOOLBAR_H } else { 0. };
        body_row = body_row.child(
            pdf_sidebar(d, t, ic, avail_w, avail_h, inset)
                .key("pdf-sidebar")
                .pt(inset),
        );
    }
    body_row = body_row.child(stage);
    let mut root = col().key("pdf-reader").grow(1.0).h_full().fill(t.bg);
    if fullscreen {
        let retracting = matches!(s.pdf_toolbar.phase, ToolbarPhase::Retracting(_));
        root = root.child(body_row).child(fullscreen_header(toolbar, width, show_toolbar, retracting));
    } else {
        root = root.child(toolbar).child(body_row);
    }
    let ops = &d.pdf_grid;
    let grid_actions = reading && grid_columns(d) >= 2
        && (ops.selected.len() >= 2 || ops.confirm_delete || d.pdf_pages_dirty || !ops.undo.is_empty());
    if palette.is_some() {
        let bottom_inset = if grid_actions { 58. } else { 0. };
        for overlay in crate::pdf_annot::ui::floating_toolbar(
            s,
            d,
            t,
            ic,
            sidebar_target,
            toolbar_h + palette_inset,
            avail_w,
            avail_h - palette_inset - bottom_inset,
        ) {
            root = root.child(overlay);
        }
    }
    if d.pdf_mode == PdfViewMode::Read && grid_columns(d) < 2 {
        let is_pending_sel = d.pdf_annots.as_ref().is_some_and(|a| {
            a.tool == crate::pdf_annot::AnnotTool::Select
                && a.pending_selection
                    .as_ref()
                    .is_some_and(|sel| !sel.rects.is_empty())
        });
        let target = crate::pdf_annot::ui::floating_target_rect(
            d,
            sidebar_target,
            toolbar_h,
            avail_w,
            avail_h,
        );
        let sel_offscreen = is_pending_sel
            && target.is_none_or(|t| t[1] + t[3] < toolbar_h || t[1] > toolbar_h + avail_h);
        if !sel_offscreen
            && let Some(picker) = crate::pdf_annot::ui::selection_picker(d, t, ic)
                .or_else(|| crate::pdf_annot::ui::selected_annot_bar(d, t, ic))
        {
            let top_clearance = if top_docked {
                palette_inset + crate::pdf_annot::ui::BAR_INSET + crate::pdf_annot::ui::BAR_THICKNESS + 8.
            } else if fullscreen && show_toolbar {
                TOOLBAR_H + 8.
            } else {
                14.
            };
            let approx_bar_size = [292.0, 38.0];
            let [left_x, top_y] = target
                .map(|target| {
                    crate::pdf_annot::ui::floating_bar_pos(
                        target,
                        approx_bar_size,
                        sidebar_target,
                        toolbar_h,
                        avail_w,
                        avail_h,
                        top_clearance,
                    )
                })
                .unwrap_or_else(|| {
                    [
                        sidebar_target + (avail_w - approx_bar_size[0]).max(0.0) * 0.5,
                        toolbar_h + top_clearance,
                    ]
                });
            root = root.child(
                row()
                    .key("pdf-annot-float-wrap")
                    .absolute(left_x, top_y)
                    .child(picker),
            );
        }
    }
    if grid_actions {
        root = root.child(grid_selection_bar(d, t, ic, ops, sidebar_target, avail_w, height));
    }
    if !hits.is_empty()
        && PDF_FIND_CACHE.with(|cache| cache.borrow_mut().doc_state_mut(d.id).results_open)
    {
        let menu_y = TOOLBAR_H + if top_docked {
            crate::pdf_annot::ui::BAR_INSET + crate::pdf_annot::ui::BAR_THICKNESS + 8.
        } else {
            4.
        };
        root = root.child(results_menu(
            d,
            t,
            hits,
            active_hit_idx,
            [width - find_width - 10., menu_y, find_width],
            height,
            avail_w,
            avail_h,
        ));
    }
    root
}
fn grid_selection_bar(
    d: &Doc,
    t: &Theme,
    ic: &crate::icons::Icons,
    ops: &GridOps,
    sidebar_w: f32,
    avail_w: f32,
    total_h: f32,
) -> El {
    let doc_id = d.id;
    let sel_count = ops.selected.len().max(1);
    let total = d.data.pages.len();
    let can_delete = sel_count > 0 && sel_count < total;
    let can_undo = !ops.undo.is_empty();
    let bar_w = 344.0_f32.min((avail_w - 24.0).max(220.0));
    let left = sidebar_w + (avail_w - bar_w).max(0.0) * 0.5;
    let top = (total_h - 58.0).max(TOOLBAR_H + 12.0);
    let page_word = if sel_count == 1 { "page" } else { "pages" };

    let mut bar = row()
        .key("pdf-grid-sel-bar")
        .absolute(left, top)
        .h(42.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(12.0)
        .fill(t.stage)
        .border(1.0, if ops.confirm_delete { t.bad } else { t.edge })
        .shadow(8.0, 26.0, color("#00000042"));

    if ops.confirm_delete {
        bar = bar
            .child(
                t.label(
                    format!("Delete {sel_count} {page_word}?"),
                    13.0,
                    600.0,
                    t.ink,
                )
                .px(4.0),
            )
            .child(el().grow(1.0))
            .child(
                row()
                    .key("grid-del-cancel")
                    .role("button")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(28.0)
                    .px(10.0)
                    .center()
                    .radius(7.0)
                    .hover(t.hover)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) {
                            d.pdf_grid.confirm_delete = false;
                        }
                        tx.animated();
                    })
                    .child(t.label("Cancel", 12.5, 500.0, t.muted)),
            )
            .child(
                row()
                    .key("grid-del-confirm")
                    .role("button")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(28.0)
                    .px(11.0)
                    .center()
                    .radius(7.0)
                    .fill(t.bad)
                    .press_scale(0.95)
                    .press_motion(ease(0.08), ease(0.14))
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        confirm_or_delete_selected(s, doc_id, true);
                    })
                    .child(t.label("Delete", 12.5, 600.0, color("#ffffff"))),
            );
    } else {
        let status = if sel_count >= 2 {
            format!("{sel_count} selected")
        } else if d.pdf_pages_dirty {
            "Unsaved order · Ctrl+S".into()
        } else {
            format!("Page {}", d.page + 1)
        };
        bar = bar
            .child(t.label(status, 12.5, 600.0, t.ink).px(4.0))
            .child(el().grow(1.0))
            .child(
                t.icon_btn("grid-move-left", "Move left (Alt+←)", &ic.chevron_left, false)
                    .size(28.0, 28.0)
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        nudge_selected_pages(s, doc_id, -1);
                    }),
            )
            .child(
                t.icon_btn("grid-move-right", "Move right (Alt+→)", &ic.chevron_right, false)
                    .size(28.0, 28.0)
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        nudge_selected_pages(s, doc_id, 1);
                    }),
            );
        if can_undo {
            bar = bar.child(
                t.icon_btn("grid-undo", "Undo page change (Ctrl+Z)", &ic.undo, false)
                    .size(28.0, 28.0)
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        restore_grid_pages(s, doc_id, false);
                    }),
            );
        }
        if can_delete {
            bar = bar.child(
                row()
                    .key("grid-del-ask")
                    .role("button")
                    .label(format!("Delete {sel_count} {page_word}"))
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(28.0)
                    .px(10.0)
                    .center()
                    .radius(7.0)
                    .hover(t.hover)
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        confirm_or_delete_selected(s, doc_id, false);
                    })
                    .child(t.label("Delete", 12.5, 600.0, t.bad)),
            );
        }
    }
    bar.w(bar_w)
}

fn pdf_sidebar(
    d: &Doc,
    t: &Theme,
    ic: &crate::icons::Icons,
    avail_w: f32,
    avail_h: f32,
    inset: f32,
) -> El {
    let sb_w = sidebar_width(d.pdf_side_tab);
    let mut tabs = t.segmented_track();
    for (key, title, icon, tab) in [
        ("ps-pages", "Page thumbnails", &ic.layers, PdfSideTab::Pages),
        (
            "ps-outline",
            "Document outline",
            &ic.outline,
            PdfSideTab::Outline,
        ),
        (
            "ps-info",
            "Document information",
            &ic.info,
            PdfSideTab::Info,
        ),
    ] {
        tabs = tabs.child(
            t.segmented_icon_btn(key, title, icon, d.pdf_side_tab == tab)
                .w(40.)
                .on_press(move |s: &mut State| {
                    if let Some(d) = s.doc_mut() {
                        d.pdf_side_tab = tab;
                    }
                }),
        );
    }
    let tab_bar = row()
        .w(sb_w)
        .h(TOOLBAR_H)
        .center()
        .border_sides([0., 0., 1., 0.], t.line)
        .child(tabs);

    let scroll_key = format!("pdf-sidebar-scroll-{}-{}", d.id, d.pdf_side_tab as u8);
    let content = match d.pdf_side_tab {
        PdfSideTab::Pages => {
            let mut items = col().w(SIDEBAR_W).padding(THUMB_GAP).gap(THUMB_GAP);
            // Follow document navigation once per page change. Browsing the
            // thumbnail list independently must never snap back to selection.
            let page = d.page;
            let key = scroll_key.clone();
            let viewport = avail_h - inset - TOOLBAR_H;
            items = items.child(
                el().key(format!("follow-{}-{page}", d.id))
                    .absolute(0., 0.)
                    .size(0., 0.)
                    .on_mount(move |s: &mut State, tx| {
                        let Some(d) = s.doc() else { return };
                        let top = page as f32 * THUMB_STRIDE;
                        let start = d.sidebar_offset;
                        if top < start || top + THUMB_STRIDE > start + viewport {
                            let y = top - (viewport - THUMB_STRIDE) / 2.;
                            tx.scroll_to_y(&key, y.max(0.));
                        }
                        tx.live_only();
                    }),
            );
            let (start, end) = sidebar_window(d.sidebar_start, d.data.pages.len());
            if start > 0 {
                items = items.child(
                    el().key("pdf-sidebar-spacer-top")
                        .h(start as f32 * THUMB_STRIDE - THUMB_GAP),
                );
            }
            for (idx, &(orig_n, rot)) in d.data.pages.iter().enumerate().take(end).skip(start) {
                let selected = idx == d.page;
                let thumb = d.thumbs.get(&(orig_n, rot));
                let (dw, dh) = if d.pdf_scan.is_some() {
                    fit_size(
                        page_ratio(d, orig_n, rot) * 384.,
                        384.,
                        THUMB_MAX_W,
                        THUMB_MAX_H,
                        0.,
                    )
                } else if let Some((_, tw, th)) = thumb {
                    fit_size(*tw, *th, THUMB_MAX_W, THUMB_MAX_H, 0.0)
                } else {
                    (130.0, THUMB_MAX_H)
                };
                let mut frame = el()
                    .size(dw, dh)
                    .radius(4.0)
                    .clip_rounded(4.0)
                    .fill(color("#ffffff"))
                    .shadow(3., 10., t.paper_shadow)
                    .border(
                        if selected { 2.0 } else { 1.0 },
                        if selected { t.accent } else { t.edge },
                    );
                if let Some(px) = &d.pdf_scan {
                    frame = frame.child(scan_layer(px, rot, dw, dh));
                } else if let Some((px, _, _)) = thumb {
                    frame = frame.child(el().size(dw, dh).pixels(px).absolute(0.0, 0.0));
                } else {
                    frame = frame.child(
                        col()
                            .size(dw, dh)
                            .fill(t.field)
                            .center()
                            .child(t.mono(orig_n.to_string(), 14.0, 600.0, t.soft))
                            .absolute(0.0, 0.0),
                    );
                }
                items = items.child(
                    col()
                        .key(format!("pdf-thumb-{idx}-{orig_n}"))
                        .h(THUMB_STRIDE - THUMB_GAP)
                        .w_full()
                        .center()
                        .gap(5.0)
                        .role("button")
                        .label(format!("Page {}", idx + 1))
                        .focusable(true)
                        .checked(selected)
                        .radius(6.)
                        .press_scale(0.98)
                        .press_motion(ease(0.09), ease(0.16))
                        .hover_group()
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            scroll_to_page(s, idx, avail_w, avail_h, tx);
                        })
                        .child(frame.group_border(if selected { t.accent } else { t.soft }))
                        .child(t.label(
                            format!("{}", idx + 1),
                            12.0,
                            if selected { 600.0 } else { 500.0 },
                            if selected { t.accent } else { t.soft },
                        )),
                );
            }
            if end < d.data.pages.len() {
                items = items.child(
                    el().key("pdf-sidebar-spacer-bottom")
                        .h((d.data.pages.len() - end) as f32 * THUMB_STRIDE - THUMB_GAP),
                );
            }
            items
        }
        PdfSideTab::Outline => {
            let mut items = col().w(sb_w).padding(12.0).gap(4.0);
            if d.pdf_meta.outline.is_empty() {
                items = items.child(
                    col()
                        .w_full()
                        .py(28.0)
                        .center()
                        .gap(6.0)
                        .child(t.label("No outline", 13.0, 500.0, t.muted))
                        .child(
                            t.label("This PDF has no embedded bookmarks.", 12., 400.0, t.soft)
                                .w_full()
                                .wrap(),
                        ),
                );
            } else {
                let resolved_outline: Vec<Option<usize>> = d
                    .pdf_meta
                    .outline
                    .iter()
                    .map(|(_, _, target_page)| {
                        d.data.pages.iter().position(|&(n, _)| n == *target_page)
                    })
                    .collect();
                let active_outline = resolved_outline
                    .iter()
                    .enumerate()
                    .filter_map(|(i, target)| target.map(|idx| (i, idx)))
                    .filter(|&(_, idx)| idx <= d.page)
                    .max_by_key(|&(i, idx)| (idx, i))
                    .map(|(i, _)| i);
                for (oi, (depth, title, _)) in d.pdf_meta.outline.iter().enumerate() {
                    let target_idx = resolved_outline[oi];
                    let pad_l = (8.0 + (*depth as f32) * 12.0).min(48.0);
                    let active = active_outline == Some(oi);
                    let label = match target_idx {
                        Some(idx) => format!("{title}, page {}", idx + 1),
                        None => format!("{title}, page deleted"),
                    };
                    let mut btn = row()
                        .key(format!("out-{oi}"))
                        .role("button")
                        .label(label)
                        .checked(active)
                        .w_full()
                        .py(6.0)
                        .pl(pad_l)
                        .pr(6.)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .fill(if active {
                            t.accent_bg
                        } else {
                            Color::TRANSPARENT
                        });
                    if let Some(idx) = target_idx {
                        btn = btn
                            .focusable(true)
                            .hover(t.field)
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                scroll_to_page(s, idx, avail_w, avail_h, tx);
                            })
                            .child(
                                t.label(
                                    title.clone(),
                                    12.0,
                                    if active { 600.0 } else { 400.0 },
                                    if active { t.accent } else { t.ink },
                                )
                                .grow(1.0)
                                .wrap_anywhere(),
                            )
                            .child(t.mono((idx + 1).to_string(), 12., 500.0, t.soft));
                    } else {
                        btn = btn
                            .disabled(true)
                            .cursor(Cursor::Default)
                            .opacity(0.45)
                            .child(
                                t.label(title.clone(), 12.0, 400.0, t.soft)
                                    .grow(1.0)
                                    .wrap_anywhere(),
                            )
                            .child(t.mono("—", 12., 500.0, t.soft));
                    }
                    items = items.child(btn);
                }
            }
            items
        }
        PdfSideTab::Info => {
            let m = &d.pdf_meta;
            let mut items = col().w(sb_w).padding(14.0).gap(10.0);
            let rows = [
                ("File", d.source_name()),
                ("Size", format_bytes(d.data.info.file_size)),
                ("Pages", d.data.pages.len().to_string()),
                ("Dimensions", m.page_size_label.clone()),
                ("PDF version", m.version.clone()),
                ("Title", m.title.clone()),
                ("Author", m.author.clone()),
                ("Creator", m.creator.clone()),
                ("Producer", m.producer.clone()),
            ];
            for (k, v) in rows {
                if v.is_empty() {
                    continue;
                }
                items = items.child(
                    col()
                        .w_full()
                        .gap(2.0)
                        .child(t.label(k, 12., 500., t.soft))
                        .child(t.label(v, 13., 400., t.ink).w_full().wrap_anywhere()),
                );
            }
            items
        }
    };

    col()
        .w(sb_w)
        .h_full()
        .fill(t.stage)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.line)
        .child(tab_bar)
        .child(
            col()
                .key(scroll_key)
                // Opening a restored outline or info panel bypasses the
                // toolbar button. Thumbnails don't need metadata at all.
                .on_mount(|s: &mut State, _tx| {
                    if s.doc().is_some_and(|d| d.pdf_side_tab != PdfSideTab::Pages) {
                        s.inspect_pdf();
                    }
                })
                .w(sb_w)
                .grow(1.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .on_scroll_offset_state(|s: &mut State, pos: ScrollPos, tx: &mut Tx| {
                    if let Some(d) = s.doc_mut()
                        && d.pdf_side_tab == PdfSideTab::Pages
                    {
                        d.sidebar_offset = pos.offset[1];
                        let start = (pos.offset[1] / THUMB_STRIDE) as usize;
                        if start != d.sidebar_start {
                            let total = d.data.pages.len();
                            let prev_window = sidebar_window(d.sidebar_start, total);
                            let next_window = sidebar_window(start, total);
                            d.sidebar_start = start;
                            d.schedule_thumbs();
                            s.dispatch_pdf();
                            if prev_window != next_window {
                                return;
                            }
                        }
                    }
                    tx.live_only();
                })
                .child(content),
        )
}

// The same source texture backs both the page and its sidebar thumbnail.
fn scan_layer(px: &rune::Pixels, rot: u8, w: f32, h: f32) -> El {
    let (iw, ih) = if rot % 2 == 0 { (w, h) } else { (h, w) };
    el().size(iw, ih)
        .pixels(px)
        .rotate(rot as f32 * std::f32::consts::FRAC_PI_2)
        .absolute((w - iw) * 0.5, (h - ih) * 0.5)
}

/// Unified continuous & adaptive page canvas (`[1, 2, 4, 8, 16]` columns matching Darkline).
/// Every page sheet lives directly under `pdf-canvas` with identical keys across column
/// transitions so Rune smoothly FLIP-animates pages between reading and grid overview.
fn read_stage(
    d: &Doc,
    t: &Theme,
    _ic: &crate::icons::Icons,
    stage_w: f32,
    stage_h: f32,
    search_hits: &[pdf::SearchHit],
    active_hit_idx: usize,
) -> El {
    if let Some(err) = &d.error {
        return col()
            .grow(1.0)
            .h_full()
            .center()
            .child(t.label(err.clone(), 14.0, 500.0, t.bad));
    }
    if d.data.pages.is_empty() {
        return col().grow(1.0).h_full().center().child(t.label(
            "Loading PDF…",
            14.0,
            400.0,
            t.soft,
        ));
    }

    let offsets = page_top_offsets(d, stage_w, stage_h);
    let stack_w = stack_width(d);
    let (cols, cell_w, _grid_w, grid_left) = grid_geometry(d, stage_w, stage_h);
    let is_grid = cols >= 2;
    let total = d.data.pages.len();

    let content_h = canvas_height(d, &offsets, cols, stage_h);

    let (start, end, center_y) = if is_grid {
        let sy = d.pdf_scroll[1].max(0.0);
        let (s, e) = grid_mounted_range(&offsets, cols, sy, stage_h);
        (s, e, sy + stage_h * 0.5)
    } else {
        let center = d.page.min(offsets.len() - 1);
        let (s, e) = mounted_range(&offsets, center, stage_h);
        (s, e, offsets[center].0)
    };

    let active_flip = GRID_FLIP.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|f| flip_is_live_for(f, d, stage_w, stage_h))
            .cloned()
    });
    let flip_map: HashMap<usize, FlipEntry> = active_flip
        .as_ref()
        .map(|f| f.entries.iter().copied().map(|e| (e.page_idx, e)).collect())
        .unwrap_or_default();

    // Draw leaving/passing pages behind staying pages so FLIP transitions layer cleanly.
    let mut draw_order: Vec<usize> = (start..end).collect();
    if let Some(fl) = active_flip.as_ref() {
        for entry in &fl.entries {
            if entry.page_idx < total && !draw_order.contains(&entry.page_idx) {
                draw_order.push(entry.page_idx);
            }
        }
        draw_order.sort_by_key(|idx| match flip_map.get(idx) {
            Some(e) if e.leaving => 0u8,
            Some(e) if e.passing => 1u8,
            _ => 2u8,
        });
    }

    let mut canvas = el().key("pdf-canvas").size(stack_w, content_h);
    let doc_id = d.id;
    let active_page = d.page;
    let grid_ops = is_grid.then_some(&d.pdf_grid);
    let drag_state = grid_ops.and_then(|o| o.page_drag.as_ref()).filter(|pd| pd.started);
    let marquee_state = grid_ops.and_then(|o| o.marquee.as_ref()).filter(|m| m.started);

    // Background drag layer for rubber-band marquee selection on empty grid space.
    if is_grid && active_flip.is_none() {
        canvas = canvas.child(
            el().key("pdf-grid-marquee-bg")
                .size(stack_w, content_h)
                .absolute(0.0, 0.0)
                .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
                    let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                        return;
                    };
                    match drag.phase {
                        rune::Phase::Down => {
                            let additive = drag.press_mods.ctrl
                                || drag.press_mods.cmd
                                || drag.press_mods.shift;
                            let base_sel = if additive {
                                grid_selection_for(d)
                            } else {
                                BTreeSet::new()
                            };
                            {
                                let ops = &mut d.pdf_grid;
                                ops.marquee = Some(MarqueeDrag {
                                    start: [drag.start_x, drag.start_y],
                                    curr: [drag.x, drag.y],
                                    base_sel,
                                    started: false,
                                });
                            }
                            tx.live_only();
                        }
                        rune::Phase::Move => {
                            let dist = drag.dx.hypot(drag.dy);
                            if dist < GRID_MARQUEE_THRESHOLD {
                                tx.live_only();
                                return;
                            }
                            let offsets = page_top_offsets(d, stage_w, stage_h);
                            let (c, cw, _gw, gl) = grid_geometry(d, stage_w, stage_h);
                            let sw = stack_width(d);
                            {
                                let ops = &mut d.pdf_grid;
                                if let Some(mq) = ops.marquee.as_mut() {
                                    mq.started = true;
                                    mq.curr = [drag.x, drag.y];
                                    let mut next = mq.base_sel.clone();
                                    let rect = [mq.start[0], mq.start[1], mq.curr[0], mq.curr[1]];
                                    next.extend(marquee_hits(
                                        d, &offsets, c, cw, gl, sw, stage_w, stage_h, rect,
                                    ));
                                    d.pdf_grid.selected = next;
                                    d.pdf_grid.confirm_delete = false;
                                }
                            }
                        }
                        rune::Phase::Up => {
                            let was_started = {
                                let ops = &mut d.pdf_grid;
                                let mq = ops.marquee.take();
                                let started = mq.is_some_and(|x| x.started);
                                if !started && !drag.cancelled() {
                                    ops.selected.clear();
                                    ops.selected.insert(d.page);
                                    ops.anchor = Some(d.page);
                                    ops.confirm_delete = false;
                                }
                                started
                            };
                            if !was_started && drag.cancelled() {
                                tx.live_only();
                            }
                        }
                    }
                }),
        );
    }

    for idx in draw_order {
        let (orig_n, rot) = d.data.pages[idx];
        let (pw, ph) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (row_top, row_h) = offsets[idx];
        let (left, top) =
            page_sheet_origin(idx, cols, cell_w, grid_left, stack_w, row_top, row_h, pw, ph);
        let flip_entry = flip_map.get(&idx).copied();
        let is_leaving = flip_entry.is_some_and(|e| e.leaving);
        let is_selected = is_grid
            && !is_leaving
            && grid_ops
                .as_ref()
                .is_some_and(|o| o.selected.contains(&idx));
        let is_dragged_source = drag_state
            .as_ref()
            .is_some_and(|pd| pd.indices.contains(&idx));
        let is_active = is_selected || (is_grid && !is_leaving && idx == active_page);
        let border_color = if is_active {
            t.accent
        } else if t.light {
            color("#0f111a14")
        } else {
            color("#ffffff18")
        };

        // Only grid transitions need a transform. Scrolling uses stable sheet positions.
        let mut sheet = el()
            .key(format!("pdf-sheet-{idx}-{orig_n}-{rot}"))
            .size(pw, ph)
            .absolute(left, top)
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(color("#ffffff"))
            .border(1.0, if is_active { t.accent } else { border_color });
        if cols < 8 {
            sheet = sheet.shadow(
                if is_grid { 2.0 } else { 6.0 },
                if is_grid { 8.0 } else { 22.0 },
                t.paper_shadow,
            );
        }

        if let (Some(fl), Some(fe)) = (active_flip.as_ref(), flip_entry) {
            let (off, sc) = if fl.armed {
                (fe.from_offset, fe.from_scale)
            } else {
                (fe.to_offset, fe.to_scale)
            };
            let sp = if fe.leaving { EXIT_SPRING } else { MOVE_SPRING };
            sheet = sheet
                .origin(0.0, 0.0)
                .offset(off[0], off[1])
                .scale(sc)
                .animated_changes()
                .offset_motion(sp)
                .scale_motion(sp);
        }

        // Layer 1: Rendered PDF page raster. In 4/8/16-up overview grids prefer the
        // consistent thumbnail cache so cards never pop between sharp LRU evictions and previews.
        let raster_px = if cols >= 4 {
            d.thumbs
                .get(&(orig_n, rot))
                .map(|(px, _, _)| px)
                .or_else(|| d.pdf_page_renders.get(&(orig_n, rot)).map(|(px, _)| px))
        } else {
            d.pdf_page_renders
                .get(&(orig_n, rot))
                .map(|(px, _)| px)
                .or_else(|| d.thumbs.get(&(orig_n, rot)).map(|(px, _, _)| px))
        };
        if let Some(px) = &d.pdf_scan {
            sheet = sheet.child(scan_layer(px, rot, pw, ph));
        } else if let Some(px) = raster_px {
            sheet = sheet.child(
                el().key(format!("pdf-img-{idx}"))
                    .w_full()
                    .h_full()
                    .pixels_fit(px, SurfaceFit::Fit)
                    .absolute(0.0, 0.0),
            );
        } else {
            sheet = sheet.child(
                col()
                    .w_full()
                    .h_full()
                    .center()
                    .child(t.mono(
                        if is_grid {
                            format!("{}", idx + 1)
                        } else {
                            format!("Page {}", idx + 1)
                        },
                        if is_grid {
                            (ph * 0.1).clamp(10.0, 16.0)
                        } else {
                            13.0
                        },
                        500.0,
                        color("#888888"),
                    ))
                    .absolute(0.0, 0.0),
            );
        }

        #[cfg(target_os = "linux")]
        if !is_grid && !is_leaving && rot == 0 {
            sheet = d.tiles.draw(sheet, orig_n, pw, ph, d.pdf_scale);
        }

        // Layer 1.25: Search highlights on mounted pages.
        let start_hit = search_hits.partition_point(|hit| hit.page_idx < idx);
        let page_hits = &search_hits[start_hit..];
        let mut previous = None;
        for (i, hit) in page_hits
            .iter()
            .take_while(|hit| hit.page_idx == idx)
            .enumerate()
        {
            let Some(rect) = hit.rect else { continue };
            let active = start_hit + i == active_hit_idx;
            if !active
                && (previous == Some(rect)
                    || search_hits
                        .get(active_hit_idx)
                        .is_some_and(|a| a.page_idx == idx && a.rect == Some(rect)))
            {
                continue;
            }
            previous = Some(rect);
            let dr = rotate_rect_cw(rect, rot);
            sheet = sheet.child(
                el().key(format!("phl-{idx}-{orig_n}-{i}"))
                    .size((dr.w * pw + 2.).max(3.), (dr.h * ph).max(3.))
                    .radius(2.)
                    .fill(if active {
                        color("#3b6eff5c")
                    } else {
                        color("#7f9cff3d")
                    })
                    .border(if active { 1. } else { 0. }, color("#2452ffaa"))
                    .absolute((dr.x * pw - 1.).max(0.), dr.y * ph)
                    .inert(),
            );
        }

        // Ink and markup sit above the page and below text selection.
        sheet = crate::pdf_annot::ui::render_page_overlays(
            sheet,
            d,
            orig_n.saturating_sub(1) as usize,
            orig_n,
            rot,
            pw,
            ph,
        );

        if !is_grid && !is_leaving {
            let links = d
                .pdf_annots
                .as_ref()
                .filter(|a| a.tool == crate::pdf_annot::AnnotTool::Select)
                .and_then(|a| a.links.get(&orig_n))
                .map(Vec::as_slice)
                .unwrap_or_default();
            // Place non-text link hit areas *under* selectable text. Rune handles
            // link presses on the text itself, including cancellation on drag.
            for (i, link) in links.iter().enumerate() {
                let r = rotate_rect_cw(link.rect, rot);
                sheet = sheet.child(
                    el().key(format!("pdf-link-{orig_n}-{i}"))
                        .absolute(r.x * pw, r.y * ph)
                        .size(r.w * pw, r.h * ph)
                        .cursor(Cursor::Pointer)
                        .click_slop(3.)
                        .on_press(move |s: &mut State, tx: &mut Tx| follow_link(s, orig_n, i, tx)),
                );
            }
            // Layer 2: Selectable text layer in single-column Read mode only.
            let scale = page_display_scale(d, orig_n, rot, pw, ph);
            if row_top + row_h >= center_y - stage_h && row_top <= center_y + row_h + stage_h {
                if let Some(runs) = d.pdf_runs.get(orig_n.saturating_sub(1) as usize) {
                    let (text_w, text_h) = if rot % 2 == 0 { (pw, ph) } else { (ph, pw) };
                    let mut sel_layer = el()
                        .key(format!("pdf-sel-{orig_n}"))
                        .size(text_w, text_h)
                        .selection_group(true)
                        .on_selection_change(move |s: &mut State, change, tx| {
                            crate::pdf_annot::ui::on_text_selection_change(
                                s, orig_n, idx, change, tx,
                            );
                        })
                        .selection_menu(
                            crate::pdf_annot::ui::build_selection_menu,
                            crate::pdf_annot::ui::on_selection_menu_pick,
                        )
                        .rotate(rot as f32 * std::f32::consts::FRAC_PI_2)
                        .absolute((pw - text_w) * 0.5, (ph - text_h) * 0.5);
                    let widths = page_run_widths(d.id, orig_n, runs);
                    for (ri, run) in runs.iter().enumerate() {
                        let rx = run.rect.x * text_w;
                        let ry = run.rect.y * text_h;
                        let rw = (run.rect.w * text_w).max(1.);
                        let rh = (run.rect.h * text_h).max(1.);
                        let advance = widths[ri];
                        let fs = if advance > 0. {
                            16. * rw / advance
                        } else {
                            run.size * scale
                        }
                        .clamp(1., 240.);
                        let mut text = rune::text(run.text.clone())
                            .key(format!("pt-{orig_n}-{ri}"))
                            .font(sans(fs, 400.).tracking(0.).lh(rh))
                            .color(Color::TRANSPARENT)
                            .selectable(true)
                            .selection_color(color("#1f4bff42"));
                        if !links.is_empty() {
                            for (i, link) in links.iter().enumerate() {
                                if let Some(range) = run.link_range(link.rect) {
                                    text = text.link(rune::Link::new(range, i.to_string()));
                                }
                            }
                            text = text.link_cursor(Cursor::Pointer).on_link(
                                move |s: &mut State, id, tx| {
                                    if let Ok(index) = id.parse() {
                                        follow_link(s, orig_n, index, tx);
                                    }
                                },
                            );
                        }
                        sel_layer = sel_layer.child(
                            el().key(format!("pr-{orig_n}-{ri}"))
                                .w(rw + 2.)
                                .h(rh)
                                .child(text)
                                .absolute(rx, ry),
                        );
                    }
                    sheet = sheet.child(sel_layer);
                }
            }
            sheet = crate::pdf_annot::ui::attach_sheet_handlers(sheet, d, idx, orig_n, rot, pw, ph);
        }

        if is_grid && !is_leaving {
            if is_dragged_source {
                sheet = sheet.child(
                    el().key(format!("pdf-gdim-{idx}"))
                        .w_full()
                        .h_full()
                        .absolute(0.0, 0.0)
                        .fill(color("#00000048"))
                        .inert(),
                );
            } else if is_selected && grid_ops.as_ref().is_some_and(|o| o.selected.len() > 1) {
                sheet = sheet.child(
                    el().key(format!("pdf-gtint-{idx}"))
                        .w_full()
                        .h_full()
                        .absolute(0.0, 0.0)
                        .fill(Color { a: 0.10, ..t.accent })
                        .inert(),
                );
            }
        }

        canvas = canvas.child(sheet);

        if is_grid && !is_leaving {
            // Unclipped outer selection ring (matches Darkline's grid_marks).
            if is_active {
                let mut ring = el()
                    .key(format!("pdf-gfocus-{idx}"))
                    .size(pw + 7.0, ph + 7.0)
                    .absolute(left - 3.5, top - 3.5)
                    .radius(7.0)
                    .border(2.5, t.accent)
                    .inert();
                if let (Some(fl), Some(fe)) = (active_flip.as_ref(), flip_entry) {
                    let (off, sc) = if fl.armed {
                        (fe.from_offset, fe.from_scale)
                    } else {
                        (fe.to_offset, fe.to_scale)
                    };
                    ring = ring
                        .origin(0.0, 0.0)
                        .offset(off[0], off[1])
                        .scale(sc)
                        .animated_changes()
                        .offset_motion(MOVE_SPRING)
                        .scale_motion(MOVE_SPRING);
                }
                canvas = canvas.child(ring);
            }

            // Page number label centered under the sheet (follows flip bottom-center).
            let mut label = el()
                .key(format!("pdf-glabel-{idx}"))
                .size(pw + 12.0, GRID_LABEL_H)
                .center()
                .absolute(left - 6.0, top + ph + GRID_LABEL_GAP)
                .inert()
                .child(t.label(
                    format!("{}", idx + 1),
                    11.5,
                    if is_active { 600.0 } else { 500.0 },
                    if is_active { t.ink } else { t.soft },
                ));
            if let (Some(fl), Some(fe)) = (active_flip.as_ref(), flip_entry) {
                let ([ox, oy], sc) = if fl.armed {
                    (fe.from_offset, fe.from_scale)
                } else {
                    (fe.to_offset, fe.to_scale)
                };
                let lx = ox + (sc - 1.0) * (pw * 0.5);
                let ly = oy + (sc - 1.0) * ph;
                label = label
                    .offset(lx, ly)
                    .animated_changes()
                    .offset_motion(MOVE_SPRING);
            }
            canvas = canvas.child(label);

            // Full-cell interactive hit target covering the sheet, cell margins, AND label:
            // - Plain click: select page
            // - Ctrl/Cmd+Click: toggle page in multi-selection
            // - Shift+Click: select contiguous range
            // - Double-click: zoom into reading that page
            // - Drag (>= 8px): rearrange single page or full multi-selected block
            if active_flip.is_none() {
                let col = idx % cols;
                let cell_left = grid_left + col as f32 * (cell_w + GRID_GAP);
                canvas = canvas.child(
                    el().key(format!("pdf-ghit-{idx}"))
                        .size(cell_w, row_h + GRID_LABEL_GAP + GRID_LABEL_H)
                        .absolute(cell_left, row_top)
                        .cursor(if drag_state.is_some() {
                            Cursor::Grabbing
                        } else {
                            Cursor::Pointer
                        })
                        .focusable(true)
                        .role("button")
                        .label(format!("Page {}", idx + 1))
                        .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
                            let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                return;
                            };
                            let total_pages = d.data.pages.len();
                            match drag.phase {
                                rune::Phase::Down => {
                                    tx.live_only();
                                }
                                rune::Phase::Move => {
                                    let dist = drag.dx.hypot(drag.dy);
                                    if dist < GRID_DRAG_THRESHOLD {
                                        tx.live_only();
                                        return;
                                    }
                                    let offsets = page_top_offsets(d, stage_w, stage_h);
                                    let (c, cw, _gw, gl) = grid_geometry(d, stage_w, stage_h);
                                    let cx = cell_left + drag.x;
                                    let cy = row_top + drag.y;
                                    let next_slot = compute_drop_slot(&offsets, c, cw, gl, cx, cy);
                                    let mut changed = false;
                                    {
                                        let ops = &mut d.pdf_grid;
                                        if ops.page_drag.is_none() {
                                            if !ops.selected.contains(&idx) {
                                                ops.selected.clear();
                                                ops.selected.insert(idx);
                                                ops.anchor = Some(idx);
                                            }
                                            ops.selected.retain(|&i| i < total_pages);
                                            let indices: Vec<usize> =
                                                ops.selected.iter().copied().collect();
                                            ops.confirm_delete = false;
                                            ops.page_drag = Some(PageDrag {
                                                indices,
                                                curr_x: cx,
                                                curr_y: cy,
                                                drop_slot: next_slot,
                                                started: true,
                                            });
                                            changed = true;
                                        } else if let Some(pd) = ops.page_drag.as_mut() {
                                            if pd.drop_slot != next_slot
                                                || (pd.curr_x - cx).abs() > 3.0
                                                || (pd.curr_y - cy).abs() > 3.0
                                            {
                                                pd.drop_slot = next_slot;
                                                pd.curr_x = cx;
                                                pd.curr_y = cy;
                                                changed = true;
                                            }
                                        }
                                    }
                                    if !changed {
                                        tx.live_only();
                                    }
                                }
                                rune::Phase::Up => {
                                    let taken_drag = d.pdf_grid.page_drag.take();
                                    if drag.cancelled() {
                                        return;
                                    }
                                    if let Some(pd) = taken_drag.filter(|pd| pd.started) {
                                        let sel: BTreeSet<usize> =
                                            pd.indices.into_iter().collect();
                                        if let Some((next_pages, next_sel)) =
                                            reorder_pages(&d.data.pages, &sel, pd.drop_slot)
                                        {
                                            let focus = *next_sel.iter().next().unwrap_or(&0);
                                            apply_page_mutation(
                                                s,
                                                doc_id,
                                                next_pages,
                                                next_sel,
                                                focus,
                                            );
                                        }
                                        return;
                                    }
                                    let mods = drag.press_mods;
                                    let mod_toggle = mods.ctrl || mods.cmd;
                                    if drag.clicks >= 2 && !mod_toggle && !mods.shift {
                                        exit_grid_to_page(s, Some(idx), true, tx);
                                        return;
                                    }
                                    {
                                        let ops = &mut d.pdf_grid;
                                        ops.confirm_delete = false;
                                        if mod_toggle {
                                            if ops.selected.contains(&idx) {
                                                if ops.selected.len() > 1 {
                                                    ops.selected.remove(&idx);
                                                }
                                            } else {
                                                ops.selected.insert(idx);
                                            }
                                            ops.anchor = Some(idx);
                                        } else if mods.shift {
                                            let anchor =
                                                ops.anchor.unwrap_or(active_page).min(total_pages - 1);
                                            let lo = anchor.min(idx);
                                            let hi = anchor.max(idx);
                                            ops.selected = (lo..=hi).collect();
                                        } else {
                                            ops.selected.clear();
                                            ops.selected.insert(idx);
                                            ops.anchor = Some(idx);
                                        }
                                    }
                                    d.page = idx;
                                    d.pdf_anchor_page = idx;
                                    d.pdf_anchor_frac = 0.0;
                                    d.pdf_page_input = TextEdit::new((idx + 1).to_string());
                                }
                            }
                        }),
                );
            }
        }
    }

    if let Some(pd) = drag_state {
        if let Some([bx, by, bw, bh]) =
            drop_bar_geometry(&offsets, cols, cell_w, grid_left, pd.drop_slot)
        {
            canvas = canvas.child(
                el().key("pdf-grid-drop-bar")
                    .size(bw, bh)
                    .absolute(bx, by)
                    .radius(2.0)
                    .fill(t.accent)
                    .inert(),
            );
        }
        let n = pd.indices.len();
        let pill_label = if n == 1 {
            format!("Move page {}", pd.indices[0] + 1)
        } else {
            format!("Move {n} pages")
        };
        canvas = canvas.child(
            row()
                .key("pdf-grid-drag-pill")
                .absolute(pd.curr_x + 14.0, (pd.curr_y - 16.0).max(4.0))
                .h(28.0)
                .px(10.0)
                .center()
                .radius(8.0)
                .fill(t.accent)
                .shadow(4.0, 14.0, color("#00000045"))
                .inert()
                .child(t.label(pill_label, 12.0, 600.0, t.action_ink)),
        );
    }

    if let Some(mq) = marquee_state {
        let x0 = mq.start[0].min(mq.curr[0]);
        let y0 = mq.start[1].min(mq.curr[1]);
        let mw = (mq.curr[0] - mq.start[0]).abs().max(2.0);
        let mh = (mq.curr[1] - mq.start[1]).abs().max(2.0);
        canvas = canvas.child(
            el().key("pdf-grid-marquee")
                .size(mw, mh)
                .absolute(x0, y0)
                .radius(3.0)
                .fill(Color { a: 0.14, ..t.accent })
                .border(1.5, t.accent)
                .inert(),
        );
    }

    col()
        .key(format!("pdf-read-scroll-{}", d.id))
        .grow(1.0)
        .h_full()
        .fill(t.desk)
        .instant_changes()
        .scroll_xy()
        .on_wheel(|s: &mut State, e: rune::WheelEvent, tx| {
            if !(e.mods.ctrl || e.mods.cmd) {
                return false;
            }
            if !e.cancelled && !e.momentum {
                let factor = (e.dy / 240.).clamp(-0.35, 0.35).exp();
                zoom_at(s, factor, Some([e.x, e.y]), e.precise && !e.notch, tx);
            }
            true
        })
        .on_magnify(|s: &mut State, e: rune::MagnifyEvent, tx| {
            zoom_at(s, 1. + e.delta, Some([e.x, e.y]), true, tx);
            true
        })
        .on_scroll_offset_state(move |s: &mut State, pos: ScrollPos, tx: &mut Tx| {
            let changed_id = {
                let Some(d) = s.doc_mut() else {
                    tx.live_only();
                    return;
                };
                if d.kind() != Kind::Pdf || d.pdf_mode != PdfViewMode::Read {
                    tx.live_only();
                    return;
                }
                let offsets = page_top_offsets(d, stage_w, stage_h);
                if let Some(target_idx) = d.pdf_pending_scroll.take() {
                    let pending_rect = take_pending_find_rect(d.id, target_idx);
                    let idx = target_idx.min(d.data.pages.len().saturating_sub(1));
                    let rot = d.data.pages.get(idx).map(|p| p.1).unwrap_or(0);
                    let y = offsets
                        .get(idx)
                        .map(|&(top, h)| {
                            find_scroll_y(top, h, pending_rect, rot, stage_h, d.pdf_fit_mode)
                        })
                        .unwrap_or(0.0);
                    let frac = pending_rect
                        .map(|rect| rotate_rect_cw(rect, rot).y.clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    d.page = idx;
                    d.pdf_anchor_page = idx;
                    d.pdf_anchor_frac = if d.pdf_fit_mode == PdfFitMode::Page {
                        0.
                    } else {
                        frac
                    };
                    d.pdf_page_input = TextEdit::new((idx + 1).to_string());
                    let x = find_scroll_x(d, idx, pending_rect, stage_w);
                    d.pdf_scroll = [x, y];
                    tx.scroll_to_instant(&format!("pdf-read-scroll-{}", d.id), x, y);
                    return;
                }
                if d.pdf_resume.is_some() || viewport_changed(d, pos.viewport[0], pos.viewport[1]) {
                    tx.live_only();
                    return;
                }
                #[cfg(target_os = "linux")]
                let moved = d.pdf_scroll.map(|x| (x / 128.) as i32)
                    != pos.offset.map(|x| (x / 128.) as i32);
                d.pdf_scroll = pos.offset;
                if pos.source != rune::ScrollSource::None {
                    clear_grid_flip(Some(d.id));
                }
                let prev = d.page;
                let cols = grid_columns(d);
                if cols >= 2 {
                    let prev_anchor = d.pdf_anchor_page;
                    let anchor_y = pos.offset[1] + STACK_PAD_Y;
                    let extra = GRID_LABEL_GAP + GRID_LABEL_H + GRID_GAP * 0.5;
                    let row_first = offsets
                        .partition_point(|&(top, h)| top + h + extra < anchor_y)
                        .min(offsets.len() - 1);
                    d.pdf_anchor_page = (row_first / cols) * cols;
                    let (top, h) = offsets[d.pdf_anchor_page];
                    d.pdf_anchor_frac = ((anchor_y - top) / h.max(1.)).clamp(0., 1.);
                    if d.pdf_anchor_page / cols != prev_anchor / cols {
                        Some(d.id)
                    } else {
                        tx.live_only();
                        None
                    }
                } else {
                    let anchor_y = pos.offset[1] + STACK_PAD_Y;
                    let index_at = |y: f32| {
                        if d.pdf_fit_mode == PdfFitMode::Page {
                            return ((y / stage_h) as usize).min(offsets.len() - 1);
                        }
                        offsets
                            .partition_point(|&(top, h)| top + h + PAGE_GAP * 0.5 < y)
                            .min(offsets.len() - 1)
                    };
                    d.page = index_at(pos.offset[1] + pos.viewport[1] * 0.5);
                    if d.pdf_fit_mode == PdfFitMode::Page {
                        let slot = pos.offset[1].max(0.) / stage_h.max(1.);
                        d.pdf_anchor_page = (slot as usize).min(offsets.len() - 1);
                        d.pdf_anchor_frac = slot.fract();
                    } else {
                        d.pdf_anchor_page = index_at(anchor_y);
                        let (top, h) = offsets[d.pdf_anchor_page];
                        d.pdf_anchor_frac = ((anchor_y - top) / h.max(1.)).clamp(0., 1.);
                    }
                    if d.page != prev {
                        d.pdf_page_input = TextEdit::new((d.page + 1).to_string());
                        Some(d.id)
                    } else {
                        tx.live_only();
                        #[cfg(target_os = "linux")]
                        if moved {
                            crate::tiles::request(s);
                        }
                        None
                    }
                }
            };
            if let Some(id) = changed_id {
                s.schedule_pdf_pages(id, stage_w);
            }
        })
        .child(canvas)
        .scroll_bars_xy_styled(
            ScrollBarStyle::native(t.edge, t.soft).always_visible(),
            ScrollBarStyle::native(t.edge, t.soft).horizontal(),
        )
}

fn reflow_controls(d: &Doc, t: &Theme, ic: &crate::icons::Icons) -> El {
    let size = d.pdf_reflow_size;
    let adjust = |key: &str, label: &str, icon: &rune::Pixels, step: f32| {
        let next = (size + step).clamp(11., 24.);
        t.segmented_icon_btn(key, label, icon, false)
            .disabled(next == size)
            .opacity(if next == size { 0.35 } else { 1. })
            .on_press(move |s: &mut State| {
                if let Some(d) = s.doc_mut() {
                    d.pdf_reflow_size = next;
                }
            })
    };
    t.segmented_track()
        .child(adjust("ref-minus", "Smaller text", &ic.minus, -1.5))
        .child(
            row()
                .w(54.)
                .center()
                .child(t.number(format!("{size} pt"), t.ink)),
        )
        .child(adjust("ref-plus", "Larger text", &ic.plus, 1.5))
}

fn reveal_reflow_hit(id: u64, page: usize, tx: &mut Tx) {
    tx.scroll_center_highlight_unless_visible_in_instant(
        format!("pdf-reflow-scroll-{id}"),
        format!("ref-pg-{page}"),
        "reflow-active",
    );
}

fn reflow_stage(d: &Doc, t: &Theme, hits: &[pdf::SearchHit], active: usize) -> El {
    let id = d.id;
    let mut hit_idx = 0;
    let mut article = col().w_full().max_w(680.).gap(32.).selection_group(true);
    for (idx, &(orig_n, _)) in d.data.pages.iter().enumerate() {
        let page_txt = d
            .pdf_texts
            .get(orig_n.saturating_sub(1) as usize)
            .map(String::as_str)
            .unwrap_or("");
        let mut card = col().key(format!("ref-pg-{idx}")).w_full().gap(6.).child(
            row()
                .w_full()
                .gap(12.)
                .center_y()
                .pb(8.)
                .child(t.number(format!("Page {}", idx + 1), t.soft))
                .child(el().grow(1.).h(1.).fill(t.line)),
        );
        // The text may arrive after the reader mounts. Anchor once, with the
        // final page heights, so entering text view keeps the current page.
        if hits.get(active).is_some_and(|hit| hit.page_idx == idx) {
            // Also reveal the first match when asynchronous indexing finishes.
            card = card.child(
                el().key(format!("reflow-match-{idx}"))
                    .absolute(0., 0.)
                    .size(0., 0.)
                    .on_mount(move |_: &mut State, tx| {
                        reveal_reflow_hit(id, idx, tx);
                        tx.live_only();
                    }),
            );
        } else if hits.is_empty()
            && idx == d.page
            && d.pdf_indexed
            && d.pdf_reflow_progress.is_none()
        {
            card = card.child(
                el().key("reflow-anchor")
                    .absolute(0., 0.)
                    .size(0., 0.)
                    .on_mount(move |_: &mut State, tx| {
                        tx.scroll_key_to(format!("ref-pg-{idx}"), 24.);
                        tx.live_only();
                    }),
            );
        }
        if page_txt.trim().is_empty() {
            card = card.child(
                t.label(
                    if d.pdf_indexing {
                        "Indexing text…"
                    } else {
                        "No selectable text on this page. It may be a scanned image."
                    },
                    13.5,
                    400.0,
                    t.soft,
                )
                .w_full()
                .wrap(),
            );
        } else {
            let mut offset = 0;
            for line in page_txt.split_inclusive('\n') {
                let trimmed = line.trim();
                let start = offset + line.len() - line.trim_start().len();
                offset += line.len();
                let mut marks = Vec::new();
                while let Some(hit) = hits.get(hit_idx) {
                    if hit.page_idx > idx || (hit.page_idx == idx && hit.page_range.start >= offset)
                    {
                        break;
                    }
                    let current = hit_idx == active;
                    hit_idx += 1;
                    if hit.page_idx != idx {
                        continue;
                    }
                    let a = hit.page_range.start.saturating_sub(start);
                    let b = hit.page_range.end.saturating_sub(start).min(trimmed.len());
                    if a < b {
                        let mark = rune::TextHighlight::new(
                            a..b,
                            color(if current { "#6b93ff88" } else { "#6b93ff38" }),
                        );
                        marks.push(if current {
                            mark.key("reflow-active")
                        } else {
                            mark
                        });
                    }
                }
                if trimmed.is_empty() {
                    card = card.child(el().h(6.0));
                } else {
                    card = card.child(
                        rune::text(trimmed.to_string())
                            .text_highlights(marks)
                            .font(
                                sans(d.pdf_reflow_size, 400.)
                                    .lh((d.pdf_reflow_size * 1.55).round()),
                            )
                            .color(t.ink)
                            .selectable(true)
                            .selection_color(color("#1f4bff38"))
                            .w_full()
                            .wrap_anywhere(),
                    );
                }
            }
        }
        article = article.child(card);
    }

    col()
        .key(format!("pdf-reflow-scroll-{id}"))
        .grow(1.0)
        .h_full()
        .fill(t.paper_bg())
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset_state(move |s: &mut State, pos: ScrollPos, tx| {
            tx.live_only();
            let Some(d) = s
                .doc_mut()
                .filter(|d| d.id == id && d.pdf_indexed && d.pdf_mode == PdfViewMode::Reflow)
            else {
                return;
            };
            if pos.max[1] <= 0. {
                return;
            }
            // Layout notifications include the unscrolled first frame and
            // changes of type size. They must not overwrite the saved place.
            if pos.source == rune::ScrollSource::None {
                if let Some(progress) = d.pdf_reflow_progress {
                    let y = progress * pos.max[1];
                    if (pos.offset[1] - y).abs() > 0.5 {
                        tx.scroll_to_instant(format!("pdf-reflow-scroll-{id}"), 0., y);
                    }
                }
            } else {
                d.pdf_reflow_progress = Some((pos.offset[1] / pos.max[1]).clamp(0., 1.));
            }
        })
        .child(
            col()
                .w_full()
                .items_center()
                .px(32.0)
                .py(24.0)
                .child(article),
        )
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    fn reader_window(size: (f32, f32)) -> rune::Runtime<State> {
        let mut s = State::empty();
        let mut doc = State::make_doc(1, None, "reader".into(), Kind::Pdf);
        doc.data.pages = vec![(1, 0), (2, 0)];
        doc.loading = false;
        s.docs.push(doc);
        s.active = Some(0);
        let mut rt = rune::Runtime::new(s, crate::view, size, rune::Env::default());
        rt.frame(0.);
        rt
    }

    fn settle(rt: &mut rune::Runtime<State>) {
        rt.frame(0.);
        rt.settle_all();
        rt.frame(1. / 60.);
    }

    fn expire_toolbar(rt: &mut rune::Runtime<State>) {
        rt.update(|s, tx| {
            poll(s, tx.clock() + 2., tx);
            poll(s, tx.clock() + 2.2, tx);
        });
        settle(rt);
    }

    #[test]
    fn fullscreen_toolbar_ignores_flybys_and_can_be_caught_mid_exit() {
        let mut rt = reader_window((960., 640.));
        rt.pointer_move(400., 300.);
        rt.set_full_screen(true);
        settle(&mut rt);
        expire_toolbar(&mut rt);
        rt.pointer_move(300., 10.);
        rt.frame(0.);
        assert!(matches!(rt.state.pdf_toolbar.phase, ToolbarPhase::Approaching(_)));
        rt.pointer_move(300., 80.);
        rt.frame(0.);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());

        rt.pointer_move(300., 9.);
        rt.frame(0.);
        rt.update(|s, tx| assert!(poll(s, tx.clock() + 0.08, tx)));
        settle(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());
        rt.pointer_move(300., TOOLBAR_H + 4.);
        rt.frame(0.);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());

        rt.pointer_move(300., 110.);
        rt.frame(0.);
        rt.update(|s, tx| assert!(!poll(s, tx.clock() + 0.2, tx)));
        rt.pointer_move(300., 20.);
        rt.frame(0.);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());
        rt.pointer_move(300., 110.);
        rt.frame(0.);
        rt.update(|s, tx| assert!(poll(s, tx.clock() + 0.4, tx)));
        rt.frame(0.);
        rt.frame(0.06);
        assert!(matches!(rt.state.pdf_toolbar.phase, ToolbarPhase::Retracting(_)));
        let y = rt.presented("pdf-toolbar").unwrap().0[1];
        assert!(y < 0. && y > -TOOLBAR_H, "partway through exit: {y}");
        rt.pointer_move(300., 16.);
        settle(&mut rt);
        assert_eq!(rt.presented("pdf-toolbar").unwrap().0, [0., 0., 960., TOOLBAR_H]);
        rt.pointer_move(300., 110.);
        rt.frame(0.);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());
        rt.pointer_move(300., 1.);
        settle(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());
    }

    #[test]
    fn fullscreen_toolbar_auto_hides_without_moving_pages_or_ink_tools() {
        use crate::pdf_annot::AnnotTool;
        let mut rt = reader_window((1280., 800.));
        rt.click("pdf-annotate");
        rt.click("ann-pen");
        rt.set_full_screen(true);
        settle(&mut rt);
        settle(&mut rt);
        let viewport = |rt: &rune::Runtime<State>| rt.presented("pdf-read-scroll-1").unwrap().0;
        assert_eq!(viewport(&rt), [0., 0., 1280., 800.]);
        assert_eq!(rt.presented("pdf-toolbar").unwrap().0, [0., 0., 1280., TOOLBAR_H]);
        let pen = rt.find("ann-pen").unwrap();
        assert!(pen.1 > TOOLBAR_H);
        rt.pointer_move(640., 500.);
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());
        assert_eq!(rt.find("ann-pen"), Some(pen));
        assert_eq!(viewport(&rt), [0., 0., 1280., 800.]);
        rt.click("ann-hl");
        assert_eq!(rt.state.doc().unwrap().pdf_annots.as_ref().unwrap().tool, AnnotTool::Highlighter);
        rt.update(crate::open_find);
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-find-input").is_some());
        assert_eq!(viewport(&rt), [0., 0., 1280., 800.]);
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.25);
        assert!(!rt.state.doc().unwrap().find_open);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());
        rt.pointer_move(640., 2.);
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());
        rt.click("pdf-next");
        assert_eq!(rt.state.doc().unwrap().page, 1);
        rt.update(|s, tx| {
            crate::key(s, &rune::Key::Escape, rune::Mods::default(), tx);
        });
        rt.set_full_screen(false);
        rt.frame(0.25);
        assert!(rt.find("tabs").is_some());
        assert!(rt.find("ann-hl").is_some());
        assert_eq!(rt.state.doc().unwrap().pdf_annots.as_ref().unwrap().tool, AnnotTool::Highlighter);
    }

    #[test]
    fn fullscreen_sidebar_and_all_drawing_docks_are_reachable_at_minimum_size() {
        let mut rt = reader_window((680., 460.));
        rt.set_full_screen(true);
        settle(&mut rt);
        rt.click("pdf-sidebar-toggle");
        assert!(rt.state.doc().unwrap().pdf_sidebar_open);
        rt.click("ps-outline");
        assert_eq!(rt.state.doc().unwrap().pdf_side_tab, PdfSideTab::Outline);
        rt.click("pdf-annotate");
        for edge in crate::pdf_annot::DockEdge::ALL {
            rt.update(|s, _| {
                s.doc_mut().unwrap().pdf_annots.as_mut().unwrap().bar_dock = edge;
            });
            rt.click("ann-pen");
            rt.pointer_move(400., 300.);
            settle(&mut rt);
            let pos = rt.find("ann-close").unwrap();
            expire_toolbar(&mut rt);
            assert!(rt.find("pdf-toolbar").is_none());
            assert_eq!(rt.find("ann-close"), Some(pos), "{edge:?}");
            rt.click("ann-close");
            assert!(!rt.state.doc().unwrap().pdf_annots.as_ref().unwrap().toolbar_open, "{edge:?}");
            rt.pointer_move(300., 1.);
            settle(&mut rt);
            rt.click("pdf-annotate");
        }
    }

    #[test]
    fn tab_reveals_fullscreen_toolbar_and_page_entry_holds_it_open() {
        let mut rt = reader_window((960., 640.));
        rt.pointer_move(500., 400.);
        rt.set_full_screen(true);
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());
        rt.update(|s, tx| {
            assert!(key(s, &rune::Key::Tab, rune::Mods::default(), tx));
        });
        settle(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some("pdf-sidebar-toggle"));
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_some());
        rt.update(|s, tx| {
            assert!(key(s, &rune::Key::Command('g'), rune::Mods::default(), tx));
        });
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-page-input").is_some());
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        settle(&mut rt);
        expire_toolbar(&mut rt);
        assert!(rt.find("pdf-toolbar").is_none());
    }

    #[test]
    fn reflow_navigates_utf8_matches_without_leaving_text_view() {
        let mut s = State::empty();
        let mut d = State::make_doc(927, None, "reflow".into(), Kind::Pdf);
        d.data.pages = vec![(2, 0), (1, 0)];
        d.pdf_meta.page_labels = vec!["iv".into(), "App-A".into()];
        assert_eq!(page_target(&d, "IV"), Some(1));
        assert_eq!(page_target(&d, "1"), Some(0));
        assert_eq!(page_target(&d, "missing"), None);
        d.pdf_texts = vec!["  İSTANBUL".into(), "Intro".into()];
        d.find_input = TextEdit::new("i");
        d.pdf_mode = PdfViewMode::Reflow;
        d.find_open = true;
        s.docs.push(d);
        s.active = Some(0);
        let mut tx = Tx::default();
        next_match(&mut s, 1, &mut tx);
        let d = s.doc().unwrap();
        let (_, results, index) = current_find_results(d);
        assert_eq!(d.pdf_mode, PdfViewMode::Reflow);
        assert_eq!((d.page, index), (1, 1));
        assert_eq!(&d.pdf_texts[0][results.hits[index].page_range.clone()], "İ");
        next_match(&mut s, 1, &mut tx);
        assert_eq!(s.doc().unwrap().page, 0);
    }

    #[test]
    fn search_snippets_emphasize_original_text_after_unicode_case_folding() {
        let theme = Theme::new(false, 680.);
        let snippet = "İstanbul · FIELD and field";
        let spans = snippet_matches(snippet, "field", &theme);
        let slices = spans
            .iter()
            .map(|s| &snippet[s.start as usize..s.end as usize])
            .collect::<Vec<_>>();
        assert_eq!(slices, ["FIELD", "field"]);
        let first = &snippet_matches(snippet, "i", &theme)[0];
        assert_eq!(&snippet[first.start as usize..first.end as usize], "İ");
        assert!(snippet_matches(snippet, "", &theme).is_empty());
    }

    #[test]
    fn find_scroll_keeps_visible_columns_stable_and_frames_offscreen_hits() {
        let mut d = State::make_doc(1, None, "search".into(), Kind::Pdf);
        d.data.pages = vec![(1, 0)];
        d.pdf_fit_mode = PdfFitMode::Custom(2.);
        d.pdf_height = 620.;
        let _ = page_top_offsets(&d, 680., 620.);
        d.pdf_scroll[0] = 100.;
        let left = PdfRect::clamped(0.1, 0.05, 0.2, 0.07);
        let right = PdfRect::clamped(0.85, 0.05, 0.9, 0.07);
        assert_eq!(find_scroll_x(&d, 0, Some(left), 680.), 100.);
        assert_eq!(
            find_scroll_x(&d, 0, Some(right), 680.),
            stack_width(&d) - 680.
        );
        assert_eq!(
            find_scroll_y(1012., 2100., Some(right), 0, 620., d.pdf_fit_mode),
            1000.
        );
    }

    #[test]
    fn fit_page_centers_current_page_and_fit_width_aligns_to_top() {
        // Portrait page filling Fit Page height (stage_h = 800, page_h = 776)
        assert_eq!(fit_scroll_y(1000.0, 776.0, 800.0, PdfFitMode::Page), 988.0);
        // Short landscape page in Fit Page is vertically centered
        assert_eq!(fit_scroll_y(1000.0, 500.0, 800.0, PdfFitMode::Page), 850.0);
        // Fit Width always frames cleanly from top of the current page
        assert_eq!(
            fit_scroll_y(1000.0, 1708.0, 800.0, PdfFitMode::Width),
            988.0
        );
        // First page never scrolls negative
        assert_eq!(fit_scroll_y(10.0, 500.0, 800.0, PdfFitMode::Page), 0.0);
    }

    #[test]
    fn landscape_pages_have_equal_margins_even_at_document_edges() {
        let mut d = State::make_doc(1, None, "mixed".into(), Kind::Pdf);
        d.data.pages = vec![(1, 1), (2, 0), (3, 0)];
        d.pdf_ratios = vec![0.5, 0.75, 2.];
        d.pdf_fit_mode = PdfFitMode::Page;
        let pages = page_top_offsets(&d, 680., 600.);
        assert_eq!(pages[0], (136., 328.));
        assert_eq!(pages[1], (612., 576.));
        assert_eq!(pages[2], (1336., 328.));
        for (i, &(top, height)) in pages.iter().enumerate() {
            assert_eq!(
                find_scroll_y(top, height, None, 0, 600., d.pdf_fit_mode),
                600. * i as f32
            );
            assert_eq!(
                fit_scroll_y(top, height, 600., d.pdf_fit_mode),
                600. * i as f32
            );
        }
    }

    #[test]
    fn resize_preserves_location_across_mixed_page_sizes_and_fit_modes() {
        let mut d = State::make_doc(1, None, "mixed".into(), Kind::Pdf);
        d.data.pages = vec![(1, 1), (2, 0), (3, 0)];
        d.pdf_ratios = vec![0.5, 0.75, 2.];
        d.pdf_fit_mode = PdfFitMode::Width;
        d.pdf_last_stage_w = 824.;
        d.pdf_height = 600.;
        d.pdf_anchor_page = 1;
        d.pdf_anchor_frac = 0.25;
        d.pdf_scroll = [0., anchor_y(&d, 824., 600.)];
        let original = d.pdf_scroll;
        assert!(!viewport_changed(&d, 824., 600.));
        assert!(viewport_changed(&d, 1224., 600.));
        d.pdf_scroll = resized_offset(&d, 1224., 900.);
        // Rotated first sheet, one gap, then a quarter of the second sheet.
        assert_eq!(d.pdf_scroll, [0., 600. + PAGE_GAP + 400.]);
        d.pdf_height = 900.;
        d.pdf_last_stage_w = 1224.;
        assert_eq!(resized_offset(&d, 824., 600.), original);

        d.pdf_fit_mode = PdfFitMode::Page;
        d.pdf_scroll = [0., 1125.];
        assert_eq!(resized_offset(&d, 824., 600.), [0., 750.]);
        d.pdf_fit_mode = PdfFitMode::Custom(3.);
        d.pdf_scroll = [180., 1125.];
        assert_eq!(resized_offset(&d, 824., 600.), d.pdf_scroll);
    }

    #[test]
    fn fit_mode_switch_targets_current_page_not_mid_page_anchor() {
        let mut s = State::new();
        let mut d = State::make_doc(1, None, "doc".into(), Kind::Pdf);
        d.data.pages = (1..=10).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 10];
        d.pdf_last_stage_w = 1340.0;
        d.pdf_height = 800.0;
        // Simulate scrolled midway between page 2 (anchor) and page 3 (current)
        d.pdf_anchor_page = 1;
        d.pdf_anchor_frac = 0.85;
        d.page = 2;
        s.docs.push(d);
        s.active = Some(0);

        let mut tx = Tx::default();
        fit(&mut s, PdfFitMode::Page, &mut tx);
        let d = s.doc().unwrap();
        assert_eq!(d.pdf_fit_mode, PdfFitMode::Page);
        assert_eq!(d.page, 2);
        assert_eq!(d.pdf_anchor_page, 2);
        assert_eq!(d.pdf_anchor_frac, 0.0);
        assert_eq!(d.pdf_page_input.text, "3");
        assert_eq!(d.pdf_scroll, [0., 1600.]);
        fit(&mut s, PdfFitMode::Width, &mut tx);
        let d = s.doc().unwrap();
        assert_eq!(d.page, 2);
        assert_eq!(
            d.pdf_scroll[1],
            page_top_offsets(d, 1340., 800.)[2].0 - STACK_PAD_Y
        );
    }

    #[test]
    fn sidebar_window_batches_rebuilds_and_covers_visible_range() {
        assert_eq!(sidebar_window(0, 0), (0, 0));
        assert_eq!(sidebar_window(0, 100), (0, 24));
        assert_eq!(sidebar_window(7, 100), (0, 24));
        assert_eq!(sidebar_window(8, 100), (0, 32));
        assert_eq!(sidebar_window(15, 100), (0, 32));
        assert_eq!(sidebar_window(16, 100), (8, 40));
        // Every start keeps at least 8 items of bottom overscan when pages remain.
        for start in 0..90 {
            let (win_start, win_end) = sidebar_window(start, 100);
            assert!(win_start <= start);
            assert!(win_end >= (start + 9).min(100));
        }
    }

    #[test]
    fn zoom_crosses_fit_page_in_both_directions_without_losing_focus() {
        for (w, h, rot) in [(1800., 840., 0), (3440., 960., 0), (760., 1100., 1)] {
            let mut s = State::new();
            let mut d = State::make_doc(31, None, "notes".into(), Kind::Pdf);
            d.data.pages = (1..=16).map(|n| (n, rot)).collect();
            d.pdf_last_stage_w = w;
            d.pdf_height = h;
            d.page = 6;
            s.docs.push(d);
            s.active = Some(0);
            let mut tx = Tx::default();
            fit(&mut s, PdfFitMode::Page, &mut tx);
            let width = |s: &State| page_dimensions(s.doc().unwrap(), 7, rot, w, h).0;
            let fit_width = width(&s);
            zoom(&mut s, 1.2, &mut tx);
            assert_eq!(grid_columns(s.doc().unwrap()), 1);
            assert!(width(&s) > fit_width);
            zoom(&mut s, 0.7, &mut tx);
            assert_eq!(s.doc().unwrap().pdf_fit_mode, PdfFitMode::Page);
            assert_eq!(s.doc().unwrap().pdf_scroll, [0., 6. * h]);
            for cols in [2, 4, 8, 16] {
                let previous = width(&s);
                zoom(&mut s, 0.8, &mut tx);
                assert_eq!(grid_columns(s.doc().unwrap()), cols);
                assert!(width(&s) < previous);
                assert_eq!(s.doc().unwrap().page, 6);
            }
            for cols in [8, 4, 2, 1] {
                let previous = width(&s);
                zoom(&mut s, 1.2, &mut tx);
                assert_eq!(grid_columns(s.doc().unwrap()), cols);
                assert!(width(&s) > previous);
            }
            assert_eq!(s.doc().unwrap().pdf_fit_mode, PdfFitMode::Page);
            assert_eq!(s.doc().unwrap().page, 6);
        }
    }

    #[test]
    fn reading_zoom_and_grid_are_stable_across_resize() {
        let mut s = State::new();
        let mut d = State::make_doc(32, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=40).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![0.7; 40];
        d.pdf_ratios[39] = 2.;
        d.pdf_last_stage_w = 1800.;
        d.pdf_height = 840.;
        s.docs.push(d);
        s.active = Some(0);
        let mut tx = Tx::default();
        for z in [0.35, 1., 1.08] {
            fit(&mut s, PdfFitMode::Custom(z), &mut tx);
            assert_eq!(grid_columns(s.doc().unwrap()), 1);
            toggle_grid(&mut s, &mut tx);
            for w in [600., 3400.] {
                let d = s.doc_mut().unwrap();
                d.pdf_last_stage_w = w;
                let (cols, cell, _, _) = grid_geometry(d, w, 840.);
                assert_eq!(cols, 4);
                assert!(page_dimensions(d, 40, 0, w, 840.).0 <= cell);
            }
            toggle_grid(&mut s, &mut tx);
            assert_eq!(s.doc().unwrap().pdf_fit_mode, PdfFitMode::Custom(z));
        }
    }

    #[test]
    fn pinch_steps_accumulate_small_events_but_ignore_inertia_and_reversals() {
        let mut pinch = PinchStep::default();
        for i in 0..7 {
            assert!(!pinch.ready(12. + i as f64 * 0.01, 1.02));
        }
        assert!(pinch.ready(12.07, 1.02));
        assert!(!pinch.ready(12.08, 1.4));
        assert!(!pinch.ready(12.3, 1.1));
        assert!(!pinch.ready(12.31, 0.9));
        assert!(pinch.ready(12.32, 0.9));
        assert!(!pinch.ready(13., 0.9));
        assert!(!pinch.ready(14., 0.9));
    }

    #[test]
    fn continuous_zoom_stops_at_fit_and_small_deltas_cannot_open_the_grid() {
        let mut s = State::empty();
        let mut d = State::make_doc(1, None, "book".into(), Kind::Pdf);
        d.data.pages = (1..=9).map(|n| (n, 0)).collect();
        d.pdf_last_stage_w = 1800.;
        d.pdf_height = 796.;
        d.pdf_fit_mode = PdfFitMode::Custom(0.75);
        s.docs.push(d);
        s.active = Some(0);
        let mut tx = Tx::default();
        for factor in [0.95, 0.98, 0.97, 0.98, 1.] {
            zoom_at(&mut s, factor, Some([900., 398.]), true, &mut tx);
            assert_eq!(s.doc().unwrap().pdf_fit_mode, PdfFitMode::Page);
        }
        zoom_at(&mut s, 1.02, Some([900., 398.]), true, &mut tx);
        let d = s.doc().unwrap();
        assert_eq!(grid_columns(d), 1);
        assert!(matches!(d.pdf_fit_mode, PdfFitMode::Custom(_)));
    }

    #[test]
    fn grid_columns_follow_document_size_and_explicit_mode() {
        let mut d = State::make_doc(1, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=9).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 9];

        // Fit modes always stay single-column.
        d.pdf_fit_mode = PdfFitMode::Width;
        assert_eq!(grid_columns(&d), 1);
        d.pdf_fit_mode = PdfFitMode::Page;
        assert_eq!(grid_columns(&d), 1);

        // Single-page PDFs never enter multi-column grid.
        let mut single = State::make_doc(2, None, "one".into(), Kind::Pdf);
        single.data.pages = vec![(1, 0)];
        single.pdf_ratios = vec![8.5 / 11.0];
        single.pdf_fit_mode = PdfFitMode::Grid(4);
        assert_eq!(grid_columns(&single), 1);

        // 9-page PDF follows Darkline ladder [1, 2, 4, 8] (never wasteful 16-up).
        for expected in [2, 4, 8] {
            d.pdf_fit_mode = PdfFitMode::Grid(expected);
            assert_eq!(grid_columns(&d), expected);
        }
        // Preview resolution scales down cleanly for overview cards.
        d.pdf_scale = 1.0;
        let pw8 = preview_edge(&d, (1, 0), 1920., 1080.);
        assert!(pw8 <= pdf::PREVIEW_EDGE && pw8 >= 128);
        assert!(pw8 <= 256, "expected tiny 8-up preview, got {pw8}");

        // 24-page PDF supports 16-up too.
        d.data.pages = (1..=24).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 24];
        d.pdf_fit_mode = PdfFitMode::Grid(16);
        assert_eq!(grid_columns(&d), 16);
        assert!(preview_edge(&d, (1, 0), 1920., 1080.) <= 128);
    }

    #[test]
    fn grid_offsets_share_monotonic_row_tops_and_toggle_restores_back() {
        let mut s = State::new();
        let mut d = State::make_doc(1, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=9).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 9];
        d.pdf_fit_mode = PdfFitMode::Page;
        d.pdf_last_stage_w = 1920.0;
        d.pdf_height = 1080.0;
        d.page = 5;
        d.pdf_scroll = [0.0, 5400.0];
        s.docs.push(d);
        s.active = Some(0);

        let mut tx = Tx::default();
        toggle_grid(&mut s, &mut tx);
        let d = s.doc().unwrap();
        let cols = grid_columns(d);
        assert_eq!(cols, 4);
        assert!(stack_width(d) <= 1920.0 + 0.5, "grid must fill viewport with no horizontal overflow");
        let offsets = page_top_offsets(d, 1920., 1080.);
        assert_eq!(offsets.len(), 9);
        assert_eq!(offsets[0].0, offsets[3].0);
        assert!(offsets[4].0 > offsets[0].0 + offsets[0].1);
        assert!(offsets[8].0 > offsets[4].0 + offsets[4].1);
        assert_eq!(d.page, 5);

        let order = render_order(d, 1920.);
        assert!(order.contains(&8));

        // Toggling grid again restores saved Fit Page mode and scroll offset for page 5.
        toggle_grid(&mut s, &mut tx);
        let d = s.doc().unwrap();
        assert_eq!(d.pdf_fit_mode, PdfFitMode::Page);
        assert_eq!(d.page, 5);
        assert_eq!(d.pdf_scroll, [0.0, 5400.0]);
    }

    #[test]
    fn grid_flip_preserves_exact_screen_rect_on_frame_zero_and_chains_midflight() {
        let mut s = State::new();
        let mut d = State::make_doc(1, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=9).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 9];
        d.pdf_fit_mode = PdfFitMode::Page;
        d.pdf_last_stage_w = 1920.0;
        d.pdf_height = 1080.0;
        d.page = 5;
        d.pdf_scroll = [0.0, 5400.0];
        s.docs.push(d);
        s.active = Some(0);

        let before = capture_layout_snapshot(s.doc().unwrap(), 1920.0, 1080.0, 0.0);
        let old_p5 = before.rects[&5];

        // Transition 1-col (page 5 at y=5400) -> 4-up grid.
        let mut tx = Tx::default();
        toggle_grid(&mut s, &mut tx);

        let d = s.doc().unwrap();
        let offsets = page_top_offsets(d, 1920.0, 1080.0);
        let (cols, cell_w, _, grid_left) = grid_geometry(d, 1920.0, 1080.0);
        let (pw, ph) = page_dimensions(d, d.data.pages[5].0, d.data.pages[5].1, 1920.0, 1080.0);
        let (left, top) = page_sheet_origin(
            5,
            cols,
            cell_w,
            grid_left,
            stack_width(d),
            offsets[5].0,
            offsets[5].1,
            pw,
            ph,
        );
        let place = [left - d.pdf_scroll[0], top - d.pdf_scroll[1]];

        let fl = GRID_FLIP.with(|slot| slot.borrow().clone()).expect("flip armed");
        assert!(fl.armed);
        let entry = fl.entries.iter().find(|e| e.page_idx == 5).expect("page 5 flip");
        // Frame 0 painted rect must equal page 5's old screen rect to sub-pixel precision.
        assert!((place[0] + entry.from_offset[0] - old_p5[0]).abs() < 0.05);
        assert!((place[1] + entry.from_offset[1] - old_p5[1]).abs() < 0.05);
        assert!((pw * entry.from_scale - old_p5[2]).abs() < 0.05);
        assert_eq!(entry.to_offset, [0.0, 0.0]);
        assert_eq!(entry.to_scale, 1.0);

        // Frame 1 poll disarms and starts spring.
        let mut tx1 = Tx::default();
        assert!(poll(&mut s, 10.0, &mut tx1));
        assert!(tx1.asked_motion && !tx1.commit.snaps());

        // Mid-flight sample must lie strictly between `from` and `to`.
        let mid_snap = capture_layout_snapshot(s.doc().unwrap(), 1920.0, 1080.0, 10.08);
        let mid_p5 = mid_snap.rects[&5];
        assert!(mid_p5[2] > pw && mid_p5[2] < old_p5[2]);

        // Clicking a different page in grid and exiting via toggle_grid must keep the clicked page.
        if let Some(d) = s.doc_mut() {
            d.page = 2;
        }
        let mut tx2 = Tx::default();
        exit_grid_to_page(&mut s, None, false, &mut tx2);
        let d = s.doc().unwrap();
        assert_eq!(d.page, 2);
        assert_eq!(d.pdf_fit_mode, PdfFitMode::Page);
    }

    #[test]
    fn grid_zoom_steps_both_directions_around_pointer() {
        let mut s = State::new();
        let mut d = State::make_doc(1, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=9).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 9];
        d.pdf_fit_mode = PdfFitMode::Grid(4);
        d.pdf_last_stage_w = 1920.0;
        d.pdf_height = 1080.0;
        let offsets = page_top_offsets(&d, 1920., 1080.);
        let (cols, cell_w, _, grid_left) = grid_geometry(&d, 1920., 1080.);
        assert_eq!(cols, 4);
        let px = grid_left + cell_w + GRID_GAP + cell_w * 0.5;
        let py = offsets[1].0 + offsets[1].1 * 0.5;
        d.pdf_scroll = [0.0, 0.0];
        s.docs.push(d);
        s.active = Some(0);

        let mut tx = Tx::default();
        // 4 -> 8 on zoom out
        zoom_at(&mut s, 0.8, Some([px, py]), false, &mut tx);
        assert_eq!(grid_columns(s.doc().unwrap()), 8);
        assert_eq!(s.doc().unwrap().page, 1);

        // 8 -> 4 -> 2 -> 1 on zoom in
        zoom_at(&mut s, 1.25, Some([px, py]), false, &mut tx);
        assert_eq!(grid_columns(s.doc().unwrap()), 4);
        zoom_at(&mut s, 1.25, Some([px, py]), false, &mut tx);
        assert_eq!(grid_columns(s.doc().unwrap()), 2);
        zoom_at(&mut s, 1.25, Some([px, py]), false, &mut tx);
        assert_eq!(grid_columns(s.doc().unwrap()), 1);
    }

    #[test]
    fn grid_reorder_moves_single_and_multi_selection_blocks() {
        let pages: Vec<(u32, u8)> = (1..=6).map(|n| (n, 0)).collect();

        // Single page forward: move page 2 (idx 1) before idx 5 (after page 5).
        let sel: BTreeSet<usize> = [1].into_iter().collect();
        let (out, new_sel) = reorder_pages(&pages, &sel, 5).unwrap();
        assert_eq!(
            out.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![1, 3, 4, 5, 2, 6]
        );
        assert_eq!(new_sel, [4].into_iter().collect());

        // Non-contiguous multi-select block: move pages 1 and 4 (idx 0, 3) to end.
        let sel: BTreeSet<usize> = [0, 3].into_iter().collect();
        let (out, new_sel) = reorder_pages(&pages, &sel, 6).unwrap();
        assert_eq!(
            out.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![2, 3, 5, 6, 1, 4]
        );
        assert_eq!(new_sel, [4, 5].into_iter().collect());

        // No-op drop returns None.
        assert!(reorder_pages(&pages, &sel, 0).is_some());
        assert!(reorder_pages(&pages, &[0].into_iter().collect(), 1).is_none());
    }

    #[test]
    fn grid_delete_requires_confirmation_keeps_one_page_and_undoes() {
        let mut s = State::new();
        let mut d = State::make_doc(77, None, "notes".into(), Kind::Pdf);
        d.data.pages = (1..=5).map(|n| (n, 0)).collect();
        d.pdf_ratios = vec![8.5 / 11.0; 5];
        d.pdf_fit_mode = PdfFitMode::Grid(4);
        d.pdf_last_stage_w = 1920.0;
        d.pdf_height = 1080.0;
        s.docs.push(d);
        s.active = Some(0);

        // Selecting all 5 pages refuses deletion.
        {
            let ops = &mut s.doc_mut().unwrap().pdf_grid;
            ops.selected = (0..5).collect();
        }
        confirm_or_delete_selected(&mut s, 77, true);
        assert_eq!(s.doc().unwrap().data.pages.len(), 5);
        assert!(s.message.contains("Can't delete"));

        // Selecting 2 pages: first call arms confirmation without deleting.
        {
            let ops = &mut s.doc_mut().unwrap().pdf_grid;
            ops.selected = [1, 3].into_iter().collect();
        }
        confirm_or_delete_selected(&mut s, 77, false);
        assert_eq!(s.doc().unwrap().data.pages.len(), 5);
        assert!(s.doc().unwrap().pdf_grid.confirm_delete);

        // Second call confirms deletion.
        confirm_or_delete_selected(&mut s, 77, false);
        assert_eq!(
            s.doc().unwrap().data.pages.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![1, 3, 5]
        );
        assert!(s.doc().unwrap().pdf_pages_dirty);

        // Undo restores all 5 pages and clears dirty; redo reapplies deletion and marks dirty again.
        restore_grid_pages(&mut s, 77, false);
        assert_eq!(s.doc().unwrap().data.pages.len(), 5);
        assert!(!s.doc().unwrap().pdf_pages_dirty);
        s.doc_mut().unwrap().pdf_anchor_page = 4;
        restore_grid_pages(&mut s, 77, true);
        assert_eq!(
            s.doc().unwrap().data.pages.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![1, 3, 5]
        );
        assert!(s.doc().unwrap().pdf_pages_dirty);
        assert_eq!(s.doc().unwrap().pdf_anchor_page, 2);
        s.doc_mut().unwrap().pdf_grid.clear_history();
    }
}
