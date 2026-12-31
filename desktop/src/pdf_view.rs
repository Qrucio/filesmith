mod memory;
use crate::engine::{Kind, format_bytes};
use crate::{
    Doc, PdfFitMode, PdfSideTab, PdfViewMode, State, fit_size, pdf,
    pdf_text::{PdfRect, PdfTextRun, rotate_rect_cw},
    ui::{Theme, color, ease, sans},
};
pub(crate) use memory::{Preferences, opening_dimensions, prepare_opening_page};
use rune::{
    Color, Cursor, El, ScrollPos, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text_input,
};
use rune_kit_core::{ScrollBar, ScrollBarStyle};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
pub(super) const TOOLBAR_H: f32 = 44.;
const PAGE_GAP: f32 = 12.;
const THUMB_STRIDE: f32 = 180.;
const THUMB_GAP: f32 = 14.;
const STACK_PAD_Y: f32 = PAGE_GAP;
pub(super) const STACK_PAD_X: f32 = PAGE_GAP;
pub(super) const SIDEBAR_W: f32 = 168.0;
const SIDEBAR_CHUNK: usize = 8;
const SIDEBAR_OVERSCAN: usize = 8;
const MAX_FIND_CACHE_ENTRIES: usize = 8;
const MAX_FIND_STATE_DOCS: usize = 16;
const MAX_RUN_WIDTH_CACHE_PAGES: usize = 64;
const MAX_VISIBLE_HITS: usize = 12;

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
    let max_w = (stage_w - STACK_PAD_X * 2.0).max(240.0);
    let max_h = (stage_h - STACK_PAD_Y * 2.0).max(220.0);
    match d.pdf_fit_mode {
        PdfFitMode::Width => {
            let w = max_w;
            (w, w / r)
        }
        PdfFitMode::Page => {
            let h = max_h;
            let w = (h * r).min(max_w);
            (w, w / r)
        }
        PdfFitMode::Custom(z) => {
            let w = custom_width(page_size(d, orig_n), rot, z);
            (w, w / r)
        }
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

    let mut y = STACK_PAD_Y;
    let mut widest = stage_w;
    let mut out = Vec::with_capacity(d.data.pages.len());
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
    navigate_find(
        s,
        Some(delta),
        None,
        true,
        d.pdf_last_stage_w,
        d.pdf_height,
        tx,
    );
}

fn navigate_find(
    s: &mut State,
    delta: Option<isize>,
    exact: Option<usize>,
    switch_to_read: bool,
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

        if d.pdf_mode != PdfViewMode::Read {
            if !switch_to_read {
                return;
            }
            d.page = idx;
            d.pdf_anchor_page = idx;
            d.pdf_anchor_frac = anchor_frac;
            d.pdf_page_input = TextEdit::new((idx + 1).to_string());
            d.pdf_resume = None;
            d.pdf_pending_scroll = Some(idx);
            d.pdf_mode = PdfViewMode::Read;
            PDF_FIND_CACHE.with(|cache| {
                cache
                    .borrow_mut()
                    .set_pending_rect(d.id, hit.rect.map(|r| (idx, r)));
            });
            d.id
        } else {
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
        }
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
        PdfFitMode::Width => [0., anchor_y(d, w, h)],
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
fn zoom_at(s: &mut State, factor: f32, x: f32, y: f32, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    if d.data.pages.is_empty() {
        return;
    }
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    let old = page_top_offsets(d, w, h);
    let abs_y = d.pdf_scroll[1] + y;
    let idx = old
        .partition_point(|&(top, height)| top + height < abs_y)
        .min(old.len() - 1);
    let (n, r) = d.data.pages[idx];
    let (pw, ph) = page_dimensions(d, n, r, w, h);
    let dx = (d.pdf_scroll[0] + x - stack_width(d) / 2.) / pw;
    let dy = (abs_y - old[idx].0) / ph;
    let z = (pw / natural_width(page_size(d, n), r) * factor).clamp(0.1, 8.);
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
fn zoom(s: &mut State, factor: f32, tx: &mut Tx) {
    let Some(d) = s.doc() else { return };
    zoom_at(s, factor, d.pdf_last_stage_w / 2., d.pdf_height / 2., tx);
}
fn rotate(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    d.pdf_rotation = (d.pdf_rotation + 1) % 4;
    prepare_opening_page(&mut d.data, 1);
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
fn jump(s: &mut State, n: usize, tx: &mut Tx) {
    let Some(d) = s.doc() else { return };
    let (w, h) = (d.pdf_last_stage_w, d.pdf_height);
    scroll_to_page(s, n, w, h, tx);
}

pub fn render_order(d: &Doc, width: f32) -> Vec<usize> {
    let offsets = page_top_offsets(d, width, d.pdf_height);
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
pub fn key(s: &mut State, key: &rune::Key, tx: &mut Tx) -> bool {
    use rune::Key;
    let Some(d) = s
        .doc()
        .filter(|d| d.kind() == Kind::Pdf && !d.loading && !d.data.pages.is_empty())
    else {
        return false;
    };
    let page = d.page;
    match key {
        Key::Text(c) if c == "f" => toggle_fullscreen(s, tx),
        Key::Text(c) if c == "t" => reflow(s),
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
                            navigate_find(s, None, Some(target), false, w, h, tx);
                        })
                        .on_key_preview(move |s: &mut State, ev, tx| {
                            let delta = match ev.key {
                                rune::Key::Enter if ev.mods.shift => -1,
                                rune::Key::Up => -1,
                                rune::Key::Down => 1,
                                _ => return false,
                            };
                            navigate_find(s, Some(delta), None, true, w, h, tx);
                            true
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| {
                            navigate_find(s, Some(1), None, true, w, h, tx);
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
                    navigate_find(s, Some(delta), None, true, w, h, tx);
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
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(d) = s.doc_mut() {
                        d.find_open = false;
                    }
                    tx.focus("pdf-search", false);
                }),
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
    width: f32,
    height: f32,
    w: f32,
    h: f32,
) -> El {
    let id = d.id;
    let query = d.find_input.text.trim().to_lowercase();
    let menu_w = (width - 272.).min(428.);
    let (start, end) = hit_window(hits.len(), active, MAX_VISIBLE_HITS);
    let visible_rows = ((height - TOOLBAR_H - 36.) / 36.).floor().clamp(3., 12.);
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
                navigate_find(s, None, Some(idx), true, w, h, tx);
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
        .absolute(width - menu_w - 10., TOOLBAR_H + 4.)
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

pub fn reader(s: &State, d: &Doc, t: &Theme, width: f32, height: f32, fullscreen: bool) -> El {
    let ic = &s.icons;

    let show_sidebar = d.pdf_sidebar_open && d.pdf_mode == PdfViewMode::Read && !fullscreen;
    let sidebar_target = if show_sidebar { SIDEBAR_W } else { 0.0 };
    let annot_bar_open = d.pdf_mode == PdfViewMode::Read
        && !fullscreen
        && d.pdf_annots.as_ref().is_some_and(|a| a.toolbar_open);
    let annot_dirty = d.pdf_annots.as_ref().is_some_and(|a| a.dirty);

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
    let show_toolbar = !fullscreen || d.find_open || d.pdf_jump_edit;
    // Annotation bar floats over the stage so toggling Edit never resizes,
    // re-anchors, scrolls, or flashes any PDF page.
    let toolbar_h = if show_toolbar { TOOLBAR_H } else { 0. };
    let avail_h = height - toolbar_h;
    let total = d.data.pages.len();
    let counter_w = 28. + 16. * total.to_string().len() as f32;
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
                .on_escape(|s: &mut State, _| {
                    if let Some(d) = s.doc_mut() {
                        d.pdf_jump_edit = false;
                    }
                })
                .on_submit(move |s: &mut State, tx: &mut Tx| {
                    let Some(d) = s.doc_mut() else { return };
                    d.pdf_jump_edit = false;
                    tx.focus("pdf-page-jump", false);
                    if let Ok(p) = d.pdf_page_input.text.trim().parse::<usize>() {
                        scroll_to_page(s, p.saturating_sub(1), avail_w, avail_h, tx);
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
            .child(t.number((d.page + 1).to_string(), t.ink))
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

    let reading = d.pdf_mode == PdfViewMode::Read;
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
                t.icon_btn("pdf-full", "Fullscreen (F)", &ic.maximize, false)
                    .on_press(toggle_fullscreen),
            );
        if s.docs.len() == 1 {
            right_group = right_group.child(crate::open_button(s, t));
        }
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
        let fit_segment = t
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
        let center_group = row()
            .key("pdf-scale-actions")
            .center_y()
            .gap(10.)
            .child(zoom_group)
            .child(t.vdivider(16.))
            .child(fit_segment);
        if !d.find_open {
            let mut view_actions = row()
                .key("pdf-view-actions")
                .center_y()
                .gap(side_gap);
            if annot_dirty && !annot_bar_open {
                view_actions = view_actions.child(
                    t.ghost_icon_label("pdf-quick-save", "Save", &ic.save, false)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            crate::pdf_annot::ui::save_pdf(s, false, tx);
                        }),
                );
            }
            right_group = view_actions
                .child(
                    t.icon_btn(
                        "pdf-annotate",
                        "Annotate & highlight (A)",
                        &ic.pen,
                        annot_bar_open,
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
            reflow_stage(d, t).on_mount(move |s: &mut State, _tx| s.index_pdf(id))
        }
    };

    // Keep closed panels out of the layout and raster queue. A width animation
    // would request a different page resolution on every intermediate frame.
    let mut body_row = row().key("pdf-body").w_full().grow(1.);
    if show_sidebar {
        body_row = body_row.child(pdf_sidebar(d, t, ic, avail_w, avail_h).key("pdf-sidebar"));
    }
    body_row = body_row.child(stage);
    let mut root = col().key("pdf-reader").grow(1.0).h_full().fill(t.bg);
    if show_toolbar {
        root = root.child(toolbar);
    }
    root = root.child(body_row);
    if annot_bar_open {
        for overlay in crate::pdf_annot::ui::floating_toolbar(
            s,
            d,
            t,
            ic,
            sidebar_target,
            toolbar_h,
            avail_w,
            avail_h,
        ) {
            root = root.child(overlay);
        }
    }
    if d.pdf_mode == PdfViewMode::Read
        && let Some(picker) = crate::pdf_annot::ui::selection_picker(d, t, ic)
            .or_else(|| crate::pdf_annot::ui::selected_annot_bar(d, t, ic))
    {
        let top_docked = annot_bar_open
            && d.pdf_annots
                .as_ref()
                .is_some_and(|a| a.bar_dock == crate::pdf_annot::DockEdge::Top);
        let top_y = toolbar_h
            + if top_docked {
                crate::pdf_annot::ui::BAR_INSET + crate::pdf_annot::ui::BAR_THICKNESS + 8.0
            } else {
                14.0
            };
        let left_x = sidebar_target + (avail_w - 280.0).max(0.0) * 0.5;
        root = root.child(
            row()
                .key("pdf-annot-float-wrap")
                .absolute(left_x, top_y)
                .child(picker),
        );
    }
    if !hits.is_empty()
        && PDF_FIND_CACHE.with(|cache| cache.borrow_mut().doc_state_mut(d.id).results_open)
    {
        root = root.child(results_menu(
            d,
            t,
            hits,
            active_hit_idx,
            width,
            height,
            avail_w,
            avail_h,
        ));
    }
    root
}
fn pdf_sidebar(d: &Doc, t: &Theme, ic: &crate::icons::Icons, avail_w: f32, avail_h: f32) -> El {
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
        .w(SIDEBAR_W)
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
            let viewport = avail_h - TOOLBAR_H;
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
                    fit_size(page_ratio(d, orig_n, rot) * 384., 384., 112., 144., 0.)
                } else if let Some((_, tw, th)) = thumb {
                    fit_size(*tw, *th, 112.0, 144.0, 0.0)
                } else {
                    (110.0, 142.0)
                };
                let mut frame = el()
                    .size(dw, dh)
                    .radius(4.0)
                    .clip_rounded(4.0)
                    .fill(color("#ffffff"))
                    .shadow(3., 10., t.paper_shadow)
                    .border(
                        if selected { 2.0 } else { 1.0 },
                        if selected { t.orange } else { t.edge },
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
                        .child(frame.group_border(if selected { t.orange } else { t.soft }))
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
            let mut items = col().w(SIDEBAR_W).padding(12.0).gap(4.0);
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
                for (oi, (depth, title, target_page)) in d.pdf_meta.outline.iter().enumerate() {
                    let target_idx = target_page.saturating_sub(1) as usize;
                    let pad_l = (8.0 + (*depth as f32) * 12.0).min(48.0);
                    let active = target_idx == d.page;
                    items = items.child(
                        row()
                            .key(format!("out-{oi}"))
                            .role("button")
                            .label(format!("{title}, page {target_page}"))
                            .focusable(true)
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
                            })
                            .hover(t.field)
                            .cursor(Cursor::Pointer)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                scroll_to_page(s, target_idx, avail_w, avail_h, tx);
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
                            .child(t.mono(target_page.to_string(), 12., 500.0, t.soft)),
                    );
                }
            }
            items
        }
        PdfSideTab::Info => {
            let m = &d.pdf_meta;
            let mut items = col().w(SIDEBAR_W).padding(14.0).gap(10.0);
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
        .w(SIDEBAR_W)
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
                .w(SIDEBAR_W)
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

/// Continuous vertical scrolling stack of ALL PDF pages with native text selection.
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
    let whole_page = d.pdf_fit_mode == PdfFitMode::Page;
    let mut stack = col()
        .key("pdf-page-stack")
        .w(stack_w)
        .items_center()
        .px(STACK_PAD_X);

    // Scroll, spacers and hit testing commit directly to the target layout.
    // Only the sheet inside its fixed slot can move, so a late page and the
    // first page follow the same short path regardless of the scroll offset.
    let center = d.page.min(offsets.len() - 1);
    let y = offsets[center].0;
    let (start, end) = mounted_range(&offsets, center, stage_h);
    if start > 0 {
        let before = if whole_page {
            start as f32 * stage_h
        } else {
            offsets[start].0 - STACK_PAD_Y
        };
        stack = stack.child(el().key("pdf-spacer-top").h(before.max(0.)));
    }
    for (idx, &(orig_n, rot)) in d.data.pages.iter().enumerate().take(end).skip(start) {
        let (width, height) = page_dimensions(d, orig_n, rot, stage_w, stage_h);
        let (pw, ph) = if whole_page {
            let w = (stage_w - 2. * STACK_PAD_X).max(240.);
            (w, w / page_ratio(d, orig_n, rot))
        } else {
            (width, height)
        };
        let (slot_h, inset) = if whole_page {
            (stage_h, (stage_h - height) * 0.5)
        } else {
            (height + PAGE_GAP, STACK_PAD_Y)
        };
        let scale = page_display_scale(d, orig_n, rot, pw, ph);
        let mut sheet = el()
            .key(format!("pdf-sheet-{idx}-{orig_n}-{rot}"))
            .size(pw, ph)
            .absolute((stack_w - 2. * STACK_PAD_X - pw) * 0.5, 0.)
            .animated_changes()
            .origin(0.5, 0.)
            .scale(width / pw)
            .scale_motion(ease(0.18))
            .offset(0., inset)
            .offset_motion(ease(0.18))
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(color("#ffffff"))
            .shadow(6., 22., t.paper_shadow)
            .border(
                1.0,
                if t.light {
                    color("#0f111a14")
                } else {
                    color("#ffffff14")
                },
            );

        // Layer 1: Rendered high-DPI PDF page raster
        if let Some(px) = &d.pdf_scan {
            sheet = sheet.child(scan_layer(px, rot, pw, ph));
        } else if let Some((px, _)) = d.pdf_page_renders.get(&(orig_n, rot)) {
            sheet = sheet.child(
                el().w_full()
                    .h_full()
                    .pixels_fit(px, SurfaceFit::Fit)
                    .absolute(0.0, 0.0),
            );
        } else if let Some((tpx, _, _)) = d.thumbs.get(&(orig_n, rot)) {
            sheet = sheet.child(
                el().w_full()
                    .h_full()
                    .pixels_fit(tpx, SurfaceFit::Fit)
                    .absolute(0.0, 0.0),
            );
        } else {
            sheet = sheet.child(
                col()
                    .w_full()
                    .h_full()
                    .center()
                    .child(t.mono(format!("Page {}", idx + 1), 13.0, 500.0, color("#888888")))
                    .absolute(0.0, 0.0),
            );
        }

        #[cfg(target_os = "linux")]
        if rot == 0 {
            // Tile keys use the final viewport resolution. Map their positions
            // back into the sheet's unscaled coordinates on high-DPI displays.
            if width < pw {
                let detail = el()
                    .size(width, height)
                    .absolute(0., 0.)
                    .origin(0., 0.)
                    .scale(pw / width)
                    .instant_changes();
                sheet = sheet.child(d.tiles.draw(detail, orig_n, width, height, d.pdf_scale));
            } else {
                sheet = d.tiles.draw(sheet, orig_n, pw, ph, d.pdf_scale);
            }
        }
        // Search hits are in page order. Only build highlights for mounted pages.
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
            // Several matches can share a word. Draw its box just once.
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
                        color("#ff941963")
                    } else {
                        color("#ffda004a")
                    })
                    .border(if active { 1. } else { 0. }, color("#b0540080"))
                    .absolute((dr.x * pw - 1.).max(0.), dr.y * ph),
            );
        }
        // Layer 1.5: Cached per-page annotation overlays (at most 2 Els: Multiply + Normal)
        // plus active live stroke buffer while drawing.
        sheet = crate::pdf_annot::ui::render_page_overlays(
            sheet,
            d,
            orig_n.saturating_sub(1) as usize,
            orig_n,
            rot,
            pw,
            ph,
        );
        // Layer 2: Selectable text layer in Read mode (real cross-line Rune selection_group!)
        // Raster overscan is wider than the area that can contain a pointer
        // selection. Avoid shaping invisible text on the outer prefetch pages.
        let (page_y, page_h) = offsets[idx];
        if page_y + page_h >= y - stage_h && page_y <= y + offsets[center].1 + stage_h {
            if let Some(runs) = d.pdf_runs.get(orig_n.saturating_sub(1) as usize) {
                // Keep a single upright coordinate system for text. Rotate
                // the group as a unit so selection follows vertical lines too.
                let (text_w, text_h) = if rot % 2 == 0 { (pw, ph) } else { (ph, pw) };
                let mut sel_layer = el()
                    .key(format!("pdf-sel-{orig_n}"))
                    .size(text_w, text_h)
                    .selection_group(true)
                    .on_selection_change(move |s: &mut State, change, tx| {
                        crate::pdf_annot::ui::on_text_selection_change(s, orig_n, idx, change, tx);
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
                    // A point size alone can't predict the advance of another
                    // font. Measure once at one cached size, then fit the PDF line.
                    let advance = widths[ri];
                    let fs = if advance > 0. {
                        16. * rw / advance
                    } else {
                        run.size * scale
                    }
                    .clamp(1., 240.);
                    sel_layer = sel_layer.child(
                        el().key(format!("pr-{orig_n}-{ri}"))
                            .w(rw + 2.)
                            .h(rh)
                            .child(
                                rune::text(run.text.clone())
                                    .key(format!("pt-{orig_n}-{ri}"))
                                    .font(sans(fs, 400.).tracking(0.).lh(rh))
                                    .color(Color::TRANSPARENT)
                                    .selectable(true)
                                    .selection_color(color("#1f4bff42")),
                            )
                            .absolute(rx, ry),
                    );
                }
                sheet = sheet.child(sel_layer);
            }
        }
        sheet = crate::pdf_annot::ui::attach_sheet_handlers(sheet, d, idx, orig_n, rot, pw, ph);

        stack = stack.child(
            el().key(format!("pdf-slot-{idx}"))
                .size(stack_w - 2. * STACK_PAD_X, slot_h)
                .clip_rounded(0.)
                .child(sheet),
        );
    }
    if end < offsets.len() {
        let (top, h) = offsets[offsets.len() - 1];
        let after = if whole_page {
            (offsets.len() - end) as f32 * stage_h
        } else {
            top + h - offsets[end].0 + PAGE_GAP
        };
        stack = stack.child(el().key("pdf-spacer-bottom").h(after.max(0.)));
    }

    if !whole_page {
        stack = stack.child(el().h(STACK_PAD_Y));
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
            zoom_at(s, (e.dy / 240.).clamp(-0.35, 0.35).exp(), e.x, e.y, tx);
            true
        })
        .on_magnify(|s: &mut State, e: rune::MagnifyEvent, tx| {
            zoom_at(s, 1. + e.delta, e.x, e.y, tx);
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
                // Apply any pending jump from Pages grid / Reset / Find once Read mounts.
                let offsets = page_top_offsets(d, stage_w, stage_h);
                if let Some(target_idx) = d.pdf_pending_scroll.take() {
                    let pending_rect = take_pending_find_rect(d.id, target_idx);
                    let idx = target_idx.min(d.data.pages.len().saturating_sub(1));
                    let rot = d.data.pages.get(idx).map(|p| p.1).unwrap_or(0);
                    let viewport_h = stage_h;
                    let y = offsets
                        .get(idx)
                        .map(|&(top, h)| {
                            find_scroll_y(top, h, pending_rect, rot, viewport_h, d.pdf_fit_mode)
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
                // Rune reports the previous pixel offset against the new viewport
                // before on_layout_tx. Don't treat this as a user scroll and lose
                // the anchor needed to position the resized document.
                if d.pdf_resume.is_some() || viewport_changed(d, pos.viewport[0], pos.viewport[1]) {
                    tx.live_only();
                    return;
                }
                #[cfg(target_os = "linux")]
                let moved = d.pdf_scroll.map(|x| (x / 128.) as i32)
                    != pos.offset.map(|x| (x / 128.) as i32);
                d.pdf_scroll = pos.offset;
                let prev = d.page;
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
            };
            if let Some(id) = changed_id {
                s.schedule_pdf_pages(id, stage_w);
            }
        })
        .child(stack)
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

fn reflow_stage(d: &Doc, t: &Theme) -> El {
    let mut article = col().w_full().max_w(680.).gap(32.).selection_group(true);
    for (idx, &(orig_n, _)) in d.data.pages.iter().enumerate() {
        let page_txt = d
            .pdf_texts
            .get(orig_n.saturating_sub(1) as usize)
            .map(|s| s.trim())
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
        if idx == d.page && d.pdf_indexed && d.pdf_reflow_progress.is_none() {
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
        if page_txt.is_empty() {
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
            for line in page_txt.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    card = card.child(el().h(6.0));
                } else {
                    card = card.child(
                        rune::text(trimmed.to_string())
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

    let id = d.id;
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
}
