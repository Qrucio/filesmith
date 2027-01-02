//! Chrome-style PDF annotation toolbar, floating quick-pickers, pointer/selection
//! handlers, overlay mounting, and FileSmith save/load orchestration.

use super::{
    AnnotColor, AnnotKind, AnnotTool, BarDrag, DockEdge, HIGHLIGHT_COLORS, HIGHLIGHT_INK_OPACITY,
    HIGHLIGHT_OPACITY, HIGHLIGHTER_WIDTHS, LiveStroke, MarkupKind, NormPoint, PEN_COLORS,
    PEN_WIDTHS, PdfAnnotState, PendingSelection, RDP_EPSILON_NORM, display_to_norm,
    merge_line_rects, norm_rect_to_display, pdf_io, pick_annotation,
    pick_annotations_along_segment, shape, simplify_rdp,
};
use crate::{
    Doc, State,
    engine::Kind,
    icons::Icons,
    pdf_text::PdfRect,
    ui::{Theme, color, ease},
};
use rune::{
    Anim, Cursor, Curve, Drag, El, Key, Mods, Phase, PopupItem, PopupMenu,
    SelectionChange, SelectionMenuContext, Spring, SurfaceFit, Transition, Tx, col, el, row,
};
use std::path::PathBuf;

pub(crate) const BAR_THICKNESS: f32 = 42.0;
pub(crate) const BAR_INSET: f32 = 14.0;
pub(crate) const BAR_DRAG_THRESHOLD: f32 = 6.0;
pub(crate) const BAR_COLLAPSE_THRESHOLD: f32 = 12.0;
const BAR_SNAP_HYSTERESIS: f32 = 0.80;
const FLICK_PROJECTION_SECS: f32 = 0.14;
const BAR_PAD: f32 = 6.0;
const BAR_GAP: f32 = 6.0;
const GRIP_SIZE: f32 = 24.0;
const SAVE_FEEDBACK: rune::WakeKey = rune::WakeKey::new(3);
const SHAPE_SNAP_WAKE: rune::WakeKey = rune::WakeKey::new(4);
const MORPH_FRAME_SECS: f64 = 1.0 / 60.0;
const ERASER_TOL_PT: f32 = 9.0;
const SELECT_TOL_PT: f32 = 7.0;

pub(crate) fn upright_page_pt(d: &Doc, orig_n: u32) -> (f32, f32) {
    d.pdf_meta
        .sizes
        .get(orig_n.saturating_sub(1) as usize)
        .copied()
        .unwrap_or((612.0, 792.0))
}

/// Effective PDF path for Poppler rasterization (uses clean-base temp copy only when an
/// originally loaded/saved annotation was erased or recolored before saving).
pub(crate) fn render_path(d: &Doc) -> Option<PathBuf> {
    if let Some(p) = d.pdf_annots.as_ref().and_then(|a| a.clean_base_path.clone()) {
        return Some(p);
    }
    d.path.clone()
}

pub(crate) fn toggle_toolbar(s: &mut State) {
    if let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
        let id = d.id;
        let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
        ann.toolbar_open = !ann.toolbar_open;
        ann.bar_drag = None;
        if !ann.toolbar_open {
            ann.tool = AnnotTool::Select;
            ann.live_stroke = None;
            ann.erase_last_pt = None;
            ann.selected = None;
        }
        ensure_loaded(s, id);
    }
}

/// Lazily load existing PDF annotations from disk in a background task.
pub(crate) fn ensure_loaded(s: &mut State, id: u64) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some(d) = s.docs.iter_mut().find(|d| d.id == id && d.kind() == Kind::Pdf) else {
        return;
    };
    let Some(path) = d.path.clone() else {
        return;
    };
    let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
    if ann.loaded || ann.loading {
        return;
    }
    ann.loading = true;
    let _ = rune::task::spawn_background("PDF annotations load", move || {
        let result = crate::pdf::open(&path).and_then(|doc| {
            let pages = doc.get_pages();
            Ok((
                pdf_io::load_annotations_from_doc(&doc)?,
                crate::pdf::links::read(&doc, &pages),
                crate::pdf::page_labels(&doc, pages.len()),
            ))
        });
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                tx.live_only();
                return;
            };
            let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
            match result {
                Ok((pages, links, labels)) => {
                    let had_any = !pages.is_empty() || !links.is_empty() || !labels.is_empty();
                    ann.links = links;
                    d.pdf_meta.page_labels = labels;
                    ann.set_loaded(pages);
                    if !had_any {
                        tx.live_only();
                    }
                }
                Err(_) => {
                    ann.loaded = true;
                    ann.loading = false;
                    tx.live_only();
                }
            }
        });
    });
}

/// Lazily generate a temporary clean-base PDF when an `in_base_raster` annotation has been
/// erased or recolored, so Poppler stops painting the stale version under our overlay.
pub(crate) fn ensure_clean_base(s: &mut State, id: u64) {
    let (Some(handle), Some(d)) = (
        s.handle.clone(),
        s.docs.iter_mut().find(|d| d.id == id && d.kind() == Kind::Pdf),
    ) else {
        return;
    };
    let Some(src) = d.path.clone() else {
        return;
    };
    let Some(ann) = d.pdf_annots.as_mut() else {
        return;
    };
    if !ann.clean_base_dirty {
        return;
    }
    if crate::pdf_raster::hides_markup() {
        ann.clean_base_dirty = false;
        ann.dirty_base_pages.clear();
        return;
    }
    ann.clean_base_dirty = false;
    if ann.deleted_source_objs.is_empty() {
        let changed_slots = std::mem::take(&mut ann.dirty_base_pages);
        ann.drop_clean_base();
        let stage_w = d.pdf_last_stage_w;
        invalidate_pdf_pages(d, &changed_slots);
        s.schedule_pdf_pages(id, stage_w);
        return;
    }
    let changed_slots = std::mem::take(&mut ann.dirty_base_pages);
    ann.clean_base_gen = ann.clean_base_gen.wrapping_add(1);
    let generation = ann.clean_base_gen;
    let deleted = ann.deleted_source_objs.clone();
    let _ = rune::task::spawn_background("PDF clean base", move || {
        let Ok(tmp) = tempfile::Builder::new()
            .prefix("filesmith-base-")
            .suffix(".pdf")
            .tempfile()
        else {
            return;
        };
        let Ok((_, path)) = tmp.keep() else {
            return;
        };
        if pdf_io::write_clean_base_copy(&src, &path, &deleted).is_err() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        handle.update(move |s: &mut State, _: &mut Tx| {
            let stage_w = {
                let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                    let _ = std::fs::remove_file(&path);
                    return;
                };
                let Some(ann) = d.pdf_annots.as_mut() else {
                    let _ = std::fs::remove_file(&path);
                    return;
                };
                if ann.clean_base_gen != generation {
                    let _ = std::fs::remove_file(&path);
                    return;
                }
                ann.drop_clean_base();
                ann.clean_base_path = Some(path);
                let w = d.pdf_last_stage_w;
                invalidate_pdf_pages(d, &changed_slots);
                w
            };
            s.schedule_pdf_pages(id, stage_w);
        });
    });
}

/// Mark only the changed page slots as stale so unchanged pages stay resident and
/// edited pages keep their previous render visible until the fresh Poppler raster lands.
fn invalidate_pdf_pages(d: &mut Doc, changed_slots: &std::collections::HashSet<usize>) {
    d.pdf_render_gen = d.pdf_render_gen.wrapping_add(1);
    d.pdf_renderers = Default::default();
    if changed_slots.is_empty() {
        return;
    }
    let page_nums: std::collections::HashSet<u32> = changed_slots
        .iter()
        .map(|&slot| slot as u32 + 1)
        .collect();
    for &key in &d.data.pages {
        if page_nums.contains(&key.0) {
            d.pdf_stale_pages.insert(key);
            d.thumbs.remove(&key);
        }
    }
    #[cfg(target_os = "linux")]
    {
        d.tiles.invalidate_pages(&page_nums);
    }
}

pub(crate) fn save_pdf_to_path(
    s: &mut State,
    id: u64,
    dest: PathBuf,
    update_path: bool,
) -> crate::engine::Result<()> {
    let pos = s
        .docs
        .iter()
        .position(|d| d.id == id && d.kind() == Kind::Pdf)
        .ok_or("Document not found")?;
    let src = s.docs[pos].path.clone().ok_or("No source PDF path")?;
    let (pages_snap, deleted_snap, changed_slots, order_snap) = {
        let d = &s.docs[pos];
        let order = d.pdf_pages_dirty.then(|| d.data.pages.clone());
        if let Some(ann) = d.pdf_annots.as_ref() {
            let mut changed = ann.dirty_base_pages.clone();
            for (&slot, list) in &ann.pages {
                if list.iter().any(|a| !a.in_base_raster) {
                    changed.insert(slot);
                }
            }
            (
                ann.pages.clone(),
                ann.deleted_source_objs.clone(),
                changed,
                order,
            )
        } else if order.is_some() {
            (
                std::collections::BTreeMap::new(),
                std::collections::HashSet::new(),
                std::collections::HashSet::new(),
                order,
            )
        } else {
            return Err("No annotations to save".into());
        }
    };
    let written = pdf_io::save_pdf_with_annotations_and_order(
        &src,
        &dest,
        &pages_snap,
        &deleted_snap,
        order_snap.as_deref(),
    )?;
    let stage_w = {
        let d = &mut s.docs[pos];
        if let Some(ann) = d.pdf_annots.as_mut() {
            ann.mark_saved(&written);
        }
        let reordered = order_snap.is_some();
        if reordered {
            d.pdf_pages_dirty = false;
            let old_to_new: std::collections::HashMap<usize, usize> = d
                .data
                .pages
                .iter()
                .enumerate()
                .map(|(new_slot, &(orig_n, _))| (orig_n.saturating_sub(1) as usize, new_slot))
                .collect();
            let old_slots: Vec<usize> = d
                .data
                .pages
                .iter()
                .map(|&(orig_n, _)| orig_n.saturating_sub(1) as usize)
                .collect();
            if let Some(ann) = d.pdf_annots.as_mut() {
                let mut next_pages = std::collections::BTreeMap::new();
                for (new_slot, &old_slot) in old_slots.iter().enumerate() {
                    if let Some(list) = ann.pages.remove(&old_slot) {
                        next_pages.insert(new_slot, list);
                    }
                }
                ann.pages = next_pages;
                ann.links = std::mem::take(&mut ann.links)
                    .into_iter()
                    .filter_map(|(old, mut links)| {
                        let page = *old_to_new.get(&(old as usize - 1))? as u32 + 1;
                        links.retain_mut(|link| {
                            if let crate::pdf::links::Target::Page(target) = &mut link.target {
                                let Some(&new) = old_to_new.get(&(*target as usize - 1)) else {
                                    return false;
                                };
                                *target = new as u32 + 1;
                            }
                            true
                        });
                        Some((page, links))
                    })
                    .collect();
                ann.undo.clear();
                ann.redo.clear();
                ann.selected = None;
                ann.pending_selection = None;
                ann.dirty_base_pages.clear();
            }
            // Remap page-indexed metadata/text/search arrays to match the saved order.
            if !d.pdf_ratios.is_empty() {
                d.pdf_ratios = old_slots
                    .iter()
                    .map(|&old| d.pdf_ratios.get(old).copied().unwrap_or(0.77))
                    .collect();
            }
            if !d.pdf_meta.page_labels.is_empty() {
                d.pdf_meta.page_labels = old_slots
                    .iter()
                    .map(|&old| d.pdf_meta.page_labels.get(old).cloned().unwrap_or_default())
                    .collect();
            }
            if !d.pdf_meta.sizes.is_empty() {
                d.pdf_meta.sizes = old_slots
                    .iter()
                    .map(|&old| d.pdf_meta.sizes.get(old).copied().unwrap_or((612., 792.)))
                    .collect();
            }
            if !d.pdf_texts.is_empty() {
                d.pdf_texts = old_slots
                    .iter()
                    .map(|&old| d.pdf_texts.get(old).cloned().unwrap_or_default())
                    .collect();
            }
            if !d.pdf_runs.is_empty() {
                d.pdf_runs = old_slots
                    .iter()
                    .map(|&old| d.pdf_runs.get(old).cloned().unwrap_or_default())
                    .collect();
            }
            d.pdf_meta.outline.retain_mut(|(_, _, target_page)| {
                let old_idx = target_page.saturating_sub(1) as usize;
                if let Some(&new_idx) = old_to_new.get(&old_idx) {
                    *target_page = (new_idx + 1) as u32;
                    true
                } else {
                    false
                }
            });
            // After writing reordered/deleted /Pages /Kids, page numbers in the saved file
            // are now 1..=len so re-map d.data.pages and invalidate in-flight/cached rasters.
            for (i, slot) in d.data.pages.iter_mut().enumerate() {
                slot.0 = (i + 1) as u32;
            }
            d.pdf_render_gen = d.pdf_render_gen.wrapping_add(1);
            d.pdf_stale_pages.clear();
            d.pdf_queue.pending.clear();
            d.thumb_queue.pending.clear();
            d.pdf_renderers = Default::default();
            d.pdf_page_renders.clear();
            d.pdf_render_lru.clear();
            d.thumbs.clear();
            d.offsets.borrow_mut().take();
            #[cfg(target_os = "linux")]
            {
                d.tiles = Default::default();
            }
            let max_idx = d.data.pages.len().saturating_sub(1);
            d.page = d.page.min(max_idx);
            d.pdf_anchor_page = d.pdf_anchor_page.min(max_idx);
            d.pdf_grid.clear_history();
        }
        if update_path {
            d.path = Some(dest);
            d.tab_width = Default::default();
            s.tab_labels.take();
        }
        if !reordered {
            if crate::pdf_raster::hides_markup() {
                // Base pages already hide markup in memory, so keep rendered pages and tiles intact
                // (zero blur/flash). Drop pooled handles so subsequent opens/thumbnails read the saved file.
                d.pdf_renderers = Default::default();
                let page_nums: std::collections::HashSet<u32> = changed_slots
                    .iter()
                    .map(|&slot| slot as u32 + 1)
                    .collect();
                for &key in &d.data.pages {
                    if page_nums.contains(&key.0) {
                        d.thumbs.remove(&key);
                    }
                }
            } else {
                invalidate_pdf_pages(d, &changed_slots);
            }
        }
        d.pdf_last_stage_w
    };
    s.message.clear();
    s.schedule_pdf_pages(id, stage_w);
    Ok(())
}

fn save_with_feedback(s: &mut State, id: u64, dest: PathBuf, update_path: bool, tx: &mut Tx) {
    s.save_confirmation = None;
    let name = dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if let Err(err) = save_pdf_to_path(s, id, dest, update_path) {
        s.message = format!("Could not save {name}: {err}");
    } else if s.doc().is_some_and(|d| d.id == id && !d.dirty()) {
        let until = tx.clock() + 1.25;
        s.save_confirmation = Some((id, until));
        tx.wake_at_key(SAVE_FEEDBACK, until);
        tx.animated();
        tx.color_motion(rune::Spring::NONE);
    }
}

pub(crate) fn save_pdf(s: &mut State, save_as: bool, tx: &mut Tx) {
    let Some(d) = s.doc().filter(|d| d.kind() == Kind::Pdf && !d.loading) else {
        return;
    };
    let id = d.id;
    let src = d.path.clone();
    if !save_as
        && let Some(path) = src
    {
        if d.dirty() {
            save_with_feedback(s, id, path, false, tx);
        }
        return;
    }
    let mut options = rune::FileDialogOptions::new().filter("PDF", &["pdf"]);
    options.title = "Save annotated PDF".into();
    options.file_name = src
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| Some("annotated.pdf".into()));
    options.directory = src
        .as_deref()
        .and_then(|p| p.parent())
        .map(|p| p.to_owned());
    tx.save_file(options, move |s: &mut State, result, tx| {
        if let Ok(Some(mut path)) = result {
            if path.extension().is_none() {
                path.set_extension("pdf");
            }
            save_with_feedback(s, id, path, true, tx);
        }
    });
}

/// Apply a markup (Highlight / Underline / StrikeOut) to the current `pending_selection`.
pub(crate) fn apply_pending_markup(
    s: &mut State,
    kind: MarkupKind,
    markup_color: AnnotColor,
    tx: &mut Tx,
) {
    let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) else {
        return;
    };
    let Some(sel) = d
        .pdf_annots
        .as_mut()
        .and_then(|a| a.pending_selection.take())
    else {
        return;
    };
    let orig_n = sel.page_slot as u32 + 1;
    let page_pt = upright_page_pt(d, orig_n);
    let opacity = if kind == MarkupKind::Highlight {
        HIGHLIGHT_OPACITY
    } else {
        1.0
    };
    let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
    if kind == MarkupKind::Highlight {
        ann.highlight_color = markup_color;
    }
    let id = ann.add_annotation(
        sel.page_slot,
        markup_color,
        opacity,
        AnnotKind::Markup {
            kind,
            rects: sel.rects,
        },
        page_pt,
    );
    ann.selected = Some((sel.page_slot, id));
    tx.clear_text_selection();
}

/// Parse a `pt-{orig_n}-{ri}` text run key into `(orig_n, run_idx)`.
fn parse_run_key(key: &str) -> Option<(u32, usize)> {
    let rest = key.strip_prefix("pt-")?;
    let (n_s, r_s) = rest.split_once('-')?;
    Some((n_s.parse().ok()?, r_s.parse().ok()?))
}

fn collect_selection_rects(
    d: &Doc,
    orig_n: u32,
    sel: &rune::TextSelection,
) -> Option<(usize, Box<[PdfRect]>, String)> {
    let page_slot = orig_n.saturating_sub(1) as usize;
    let runs = d.pdf_runs.get(page_slot)?;
    let mut rects = Vec::new();
    for st in sel.texts() {
        if !st.is_selected() {
            continue;
        }
        let Some((run_orig_n, ri)) = st.key().and_then(parse_run_key) else {
            continue;
        };
        if run_orig_n != orig_n {
            continue;
        }
        let Some(run) = runs.get(ri) else {
            continue;
        };
        let range = st.range();
        if let Some(r) = run.selection_rect(range.start, range.end) {
            rects.push(r);
        }
    }
    if rects.is_empty() {
        return None;
    }
    let merged = merge_line_rects(&rects);
    let preview = sel.text().trim().chars().take(60).collect::<String>();
    Some((page_slot, merged, preview))
}

fn clear_pending_for_slot(d: &mut Doc, slot: usize) -> bool {
    d.pdf_annots.as_mut().is_some_and(|a| {
        if a.pending_selection
            .as_ref()
            .is_some_and(|p| p.page_slot == slot)
        {
            a.pending_selection = None;
            true
        } else {
            false
        }
    })
}

pub(crate) fn on_text_selection_change(
    s: &mut State,
    orig_n: u32,
    page_idx: usize,
    change: &SelectionChange,
    tx: &mut Tx,
) {
    let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) else {
        tx.live_only();
        return;
    };
    let slot = orig_n.saturating_sub(1) as usize;
    // Handle `cleared()` before `dragging()`: clicking empty space clears the
    // selection on pointer-down while `dragging()` is true, and Rune does not
    // send a second callback on pointer-up when the selection stays empty.
    if change.cleared() {
        if !clear_pending_for_slot(d, slot) {
            tx.live_only();
        }
        return;
    }
    if change.dragging() {
        if !clear_pending_for_slot(d, slot) {
            tx.live_only();
        }
        return;
    }
    let Some(sel) = change.selection() else {
        if !clear_pending_for_slot(d, slot) {
            tx.live_only();
        }
        return;
    };
    let Some((page_slot, rects, preview)) = collect_selection_rects(d, orig_n, sel) else {
        if !clear_pending_for_slot(d, slot) {
            tx.live_only();
        }
        return;
    };
    let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
    ann.selected = None;
    ann.pending_selection = Some(PendingSelection {
        page_slot,
        page_idx,
        rects,
        text_preview: preview,
    });
}

pub(crate) fn build_selection_menu(
    s: &State,
    ctx: &SelectionMenuContext,
    mut menu: PopupMenu,
) -> PopupMenu {
    let Some(d) = s.doc().filter(|d| d.kind() == Kind::Pdf) else {
        return menu;
    };
    if ctx.text().trim().is_empty() {
        return menu;
    }
    let has_pending = d
        .pdf_annots
        .as_ref()
        .is_some_and(|a| a.pending_selection.is_some());
    if !has_pending {
        return menu;
    }
    let mut color_menu = PopupMenu::new();
    for (ci, (name, _)) in HIGHLIGHT_COLORS.iter().enumerate() {
        color_menu = color_menu.item(PopupItem::new(format!("hl-color-{ci}"), *name));
    }
    menu = menu
        .separator()
        .item(PopupItem::new("hl-default", "Highlight"))
        .submenu("Highlight color", color_menu)
        .item(PopupItem::new("hl-underline", "Underline"))
        .item(PopupItem::new("hl-strikeout", "Strikethrough"));
    menu
}

pub(crate) fn on_selection_menu_pick(
    s: &mut State,
    id: &str,
    _ctx: &SelectionMenuContext,
    tx: &mut Tx,
) {
    let default_color = s
        .doc()
        .and_then(|d| d.pdf_annots.as_ref())
        .map(|a| a.highlight_color)
        .unwrap_or(HIGHLIGHT_COLORS[0].1);
    if id == "hl-default" {
        apply_pending_markup(s, MarkupKind::Highlight, default_color, tx);
    } else if id == "hl-underline" {
        apply_pending_markup(s, MarkupKind::Underline, PEN_COLORS[2].1, tx);
    } else if id == "hl-strikeout" {
        apply_pending_markup(s, MarkupKind::StrikeOut, PEN_COLORS[2].1, tx);
    } else if let Some(rest) = id.strip_prefix("hl-color-")
        && let Ok(ci) = rest.parse::<usize>()
        && let Some(&(_, c)) = HIGHLIGHT_COLORS.get(ci)
    {
        apply_pending_markup(s, MarkupKind::Highlight, c, tx);
    }
}

/// Undo/redo & annotation keyboard shortcuts.
pub(crate) fn key(s: &mut State, key: &Key, mods: Mods, tx: &mut Tx) -> bool {
    let Some(d) = s.doc().filter(|d| d.kind() == Kind::Pdf && !d.loading) else {
        return false;
    };
    let doc_id = d.id;
    match key {
        Key::Command('s') => {
            save_pdf(s, mods.shift, tx);
            return true;
        }
        Key::Command('z') => {
            let mut need_clean = false;
            if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                let changed = if mods.shift { ann.redo() } else { ann.undo() };
                if changed {
                    need_clean = ann.clean_base_dirty;
                }
            }
            if need_clean {
                ensure_clean_base(s, doc_id);
            }
            return true;
        }
        Key::Command('y') => {
            let mut need_clean = false;
            if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut())
                && ann.redo()
            {
                need_clean = ann.clean_base_dirty;
            }
            if need_clean {
                ensure_clean_base(s, doc_id);
            }
            return true;
        }
        Key::Delete | Key::Backspace
            if s.doc()
                .and_then(|d| d.pdf_annots.as_ref())
                .is_some_and(|a| a.selected.is_some()) =>
        {
            let mut need_clean = false;
            if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut())
                && let Some((slot, id)) = ann.selected.take()
            {
                ann.remove_by_id(slot, id, false);
                need_clean = ann.clean_base_dirty;
            }
            if need_clean {
                ensure_clean_base(s, doc_id);
            }
            return true;
        }
        Key::Escape
            if s.doc().and_then(|d| d.pdf_annots.as_ref()).is_some_and(|a| {
                a.pending_selection.is_some()
                    || a.selected.is_some()
                    || a.tool != AnnotTool::Select
                    || a.toolbar_open
            }) =>
        {
            if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                if ann.pending_selection.take().is_some() {
                    tx.clear_text_selection();
                } else if ann.selected.take().is_some() {
                    // deselect
                } else if ann.tool != AnnotTool::Select {
                    ann.tool = AnnotTool::Select;
                    ann.live_stroke = None;
                } else {
                    ann.toolbar_open = false;
                    ann.bar_drag = None;
                }
            }
            return true;
        }
        Key::Text(c) if c == "a" && !mods.cmd && !mods.ctrl => {
            toggle_toolbar(s);
            return true;
        }
        // Tool shortcuts work anytime on a PDF (auto-opening the toolbar for draw/highlight/erase).
        Key::Text(c) if c == "p" && !mods.cmd && !mods.ctrl => {
            activate_tool_and_bar(s, doc_id, AnnotTool::Pen);
            return true;
        }
        Key::Text(c) if c == "e" && !mods.cmd && !mods.ctrl => {
            activate_tool_and_bar(s, doc_id, AnnotTool::Eraser);
            return true;
        }
        Key::Text(c) if c == "h" && !mods.cmd && !mods.ctrl => {
            let has_sel = s
                .doc()
                .and_then(|d| d.pdf_annots.as_ref())
                .is_some_and(|a| a.pending_selection.is_some());
            if has_sel {
                let c = s
                    .doc()
                    .and_then(|d| d.pdf_annots.as_ref())
                    .map(|a| a.highlight_color)
                    .unwrap_or(HIGHLIGHT_COLORS[0].1);
                apply_pending_markup(s, MarkupKind::Highlight, c, tx);
            } else {
                activate_tool_and_bar(s, doc_id, AnnotTool::Highlighter);
            }
            return true;
        }
        Key::Text(c) if c == "u" && !mods.cmd && !mods.ctrl => {
            let has_sel = s
                .doc()
                .and_then(|d| d.pdf_annots.as_ref())
                .is_some_and(|a| a.pending_selection.is_some());
            if has_sel {
                apply_pending_markup(s, MarkupKind::Underline, PEN_COLORS[2].1, tx);
                return true;
            }
        }
        Key::Text(c) if c == "x" && !mods.cmd && !mods.ctrl => {
            let has_sel = s
                .doc()
                .and_then(|d| d.pdf_annots.as_ref())
                .is_some_and(|a| a.pending_selection.is_some());
            if has_sel {
                apply_pending_markup(s, MarkupKind::StrikeOut, PEN_COLORS[2].1, tx);
                return true;
            }
        }
        Key::Text(c) if c == "v" && !mods.cmd && !mods.ctrl => {
            let open = s
                .doc()
                .and_then(|d| d.pdf_annots.as_ref())
                .is_some_and(|a| a.toolbar_open || a.tool != AnnotTool::Select);
            if open {
                set_tool(s, AnnotTool::Select);
                return true;
            }
        }
        _ => {}
    }
    let toolbar_open = s
        .doc()
        .and_then(|d| d.pdf_annots.as_ref())
        .is_some_and(|a| a.toolbar_open);
    if toolbar_open && !mods.cmd && !mods.ctrl {
        match key {
            Key::Text(c) if c == "[" || c == "]" => {
                let delta: isize = if c == "]" { 1 } else { -1 };
                if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                    match ann.tool {
                        AnnotTool::Pen => {
                            let idx = PEN_WIDTHS
                                .iter()
                                .position(|&(_, w)| (w - ann.pen_width_pt).abs() < 0.1)
                                .unwrap_or(1) as isize;
                            let next = (idx + delta).clamp(0, PEN_WIDTHS.len() as isize - 1) as usize;
                            ann.pen_width_pt = PEN_WIDTHS[next].1;
                        }
                        AnnotTool::Highlighter => {
                            let idx = HIGHLIGHTER_WIDTHS
                                .iter()
                                .position(|&(_, w)| (w - ann.highlighter_width_pt).abs() < 0.1)
                                .unwrap_or(1) as isize;
                            let next = (idx + delta)
                                .clamp(0, HIGHLIGHTER_WIDTHS.len() as isize - 1) as usize;
                            ann.highlighter_width_pt = HIGHLIGHTER_WIDTHS[next].1;
                        }
                        _ => return false,
                    }
                    return true;
                }
            }
            Key::Text(c) if c == "c" => {
                if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                    match ann.tool {
                        AnnotTool::Pen => {
                            let idx = PEN_COLORS
                                .iter()
                                .position(|&(_, col)| col == ann.pen_color)
                                .unwrap_or(0);
                            ann.pen_color = PEN_COLORS[(idx + 1) % PEN_COLORS.len()].1;
                            return true;
                        }
                        AnnotTool::Highlighter | AnnotTool::Select => {
                            let idx = HIGHLIGHT_COLORS
                                .iter()
                                .position(|&(_, col)| col == ann.highlight_color)
                                .unwrap_or(0);
                            ann.highlight_color =
                                HIGHLIGHT_COLORS[(idx + 1) % HIGHLIGHT_COLORS.len()].1;
                            return true;
                        }
                        AnnotTool::Eraser => {}
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn activate_tool_and_bar(s: &mut State, doc_id: u64, tool: AnnotTool) {
    if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id && d.kind() == Kind::Pdf) {
        let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
        ann.toolbar_open = true;
        ann.bar_drag = None;
        ann.tool = tool;
        ann.live_stroke = None;
        ann.erase_last_pt = None;
        if tool != AnnotTool::Select {
            ann.pending_selection = None;
            ann.selected = None;
        }
    }
    ensure_loaded(s, doc_id);
}

fn tool_cursor(ann: Option<&PdfAnnotState>, tool: AnnotTool) -> Cursor {
    use std::cell::RefCell;
    use std::collections::HashMap;
    type CursorKey = (u8, [u8; 3], u32);
    thread_local! {
        static CURSORS: RefCell<HashMap<CursorKey, rune::CursorImage>> =
            RefCell::new(HashMap::new());
    }
    match tool {
        AnnotTool::Select => Cursor::Default,
        AnnotTool::Eraser => {
            let key = (1, [0, 0, 0], (ERASER_TOL_PT * 2.0) as u32);
            CURSORS.with(|map| {
                let mut m = map.borrow_mut();
                if let Some(img) = m.get(&key) {
                    return Cursor::Image(*img);
                }
                let (w, h, rgba, hot) = super::raster::build_eraser_cursor(ERASER_TOL_PT * 2.2);
                if let Some(img) = rune::CursorImage::rgba(w, h, &rgba, hot, 2.0) {
                    m.insert(key, img);
                    Cursor::Image(img)
                } else {
                    Cursor::Crosshair
                }
            })
        }
        AnnotTool::Pen => {
            let c = ann.map(|a| a.pen_color).unwrap_or(PEN_COLORS[1].1);
            let w_pt = ann.map(|a| a.pen_width_pt).unwrap_or(PEN_WIDTHS[1].1);
            let key = (2, c.0, (w_pt * 10.0).round() as u32);
            CURSORS.with(|map| {
                let mut m = map.borrow_mut();
                if let Some(img) = m.get(&key) {
                    return Cursor::Image(*img);
                }
                let (w, h, rgba, hot) = super::raster::build_nib_cursor(c.0, w_pt.max(6.0), false);
                if let Some(img) = rune::CursorImage::rgba(w, h, &rgba, hot, 2.0) {
                    m.insert(key, img);
                    Cursor::Image(img)
                } else {
                    Cursor::Crosshair
                }
            })
        }
        AnnotTool::Highlighter => {
            let c = ann.map(|a| a.highlight_color).unwrap_or(HIGHLIGHT_COLORS[0].1);
            let w_pt = ann
                .map(|a| a.highlighter_width_pt)
                .unwrap_or(HIGHLIGHTER_WIDTHS[1].1);
            let key = (3, c.0, (w_pt * 10.0).round() as u32);
            CURSORS.with(|map| {
                let mut m = map.borrow_mut();
                if let Some(img) = m.get(&key) {
                    return Cursor::Image(*img);
                }
                let (w, h, rgba, hot) = super::raster::build_nib_cursor(c.0, w_pt.min(26.0), true);
                if let Some(img) = rune::CursorImage::rgba(w, h, &rgba, hot, 2.0) {
                    m.insert(key, img);
                    Cursor::Image(img)
                } else {
                    Cursor::Crosshair
                }
            })
        }
    }
}

fn set_tool(s: &mut State, tool: AnnotTool) {
    if let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
        let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
        ann.tool = tool;
        ann.live_stroke = None;
        ann.erase_last_pt = None;
        if tool != AnnotTool::Select {
            ann.pending_selection = None;
            ann.selected = None;
        }
    }
}

/// Poll handler driving hold-to-snap dwell detection, smooth morph interpolation,
/// and the subtle snap confirmation pulse ring with zero view rebuilds.
pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(doc_id) = s.doc().filter(|d| d.kind() == Kind::Pdf).map(|d| d.id) else {
        return false;
    };
    let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id) else {
        return false;
    };
    let runs_ptr = d.pdf_runs.as_slice();
    let Some(live) = d.pdf_annots.as_mut().and_then(|a| a.live_stroke.as_mut()) else {
        return false;
    };
    let Some(sh) = live.shape.as_mut() else {
        return false;
    };

    let dwell = if live.highlighter {
        shape::HIGHLIGHTER_HOLD_SECS
    } else {
        shape::PEN_HOLD_SECS
    };

    // Trigger hold-to-snap recognition once the pointer has rested within HOLD_STILL_RADIUS_PT.
    if sh.snapped.is_none() && !sh.attempted && now >= sh.hold_since + dwell {
        sh.attempted = true;
        let page_pt = live.upright_page_pt;
        let result = if live.highlighter {
            let page_runs = runs_ptr
                .get(live.page_slot)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            shape::snap_highlighter_to_text(&live.points, live.width_pt, page_pt, page_runs)
                .map(|rects| shape::SnapResult::TextHighlight { rects })
                .or_else(|| {
                    shape::recognize_highlighter_line(&live.points, page_pt)
                        .map(shape::SnapResult::Shape)
                })
        } else {
            shape::recognize_shape(&live.points, page_pt).map(shape::SnapResult::Shape)
        };
        if let Some(result) = result {
            let from_points = shape::resample_norm(&live.points, 64, page_pt);
            let origin_start = live.points[0];
            let stroke_end = *live.points.last().unwrap_or(&origin_start);
            sh.snapped = Some(shape::SnappedLive {
                result,
                from_points,
                snap_at: now,
                origin_start,
                stroke_end,
                anim_done: false,
            });
            live.render_snap_frame(now);
            tx.wake_at_key(SHAPE_SNAP_WAKE, now + MORPH_FRAME_SECS);
            tx.live_only();
            return false;
        }
        tx.live_only();
        return false;
    }

    // Advance morph + snap confirmation pulse frames while animating.
    let keep_animating = if let Some(sn) = sh.snapped.as_mut() {
        if sn.anim_done {
            false
        } else {
            let morph_done = now - sn.snap_at >= shape::SNAP_MORPH_SECS;
            let pulse_done = now - sn.snap_at >= shape::SNAP_PULSE_SECS;
            live.render_snap_frame(now);
            if morph_done && pulse_done {
                if let Some(sn2) = live.shape.as_mut().and_then(|st| st.snapped.as_mut()) {
                    sn2.anim_done = true;
                }
                false
            } else {
                true
            }
        }
    } else {
        false
    };

    if keep_animating {
        tx.wake_at_key(SHAPE_SNAP_WAKE, now + MORPH_FRAME_SECS);
    }
    tx.live_only();
    false
}

/// Add the invisible annotation hit/draw layer on a mounted PDF page when a drawing/eraser
/// tool is active, or attach right-click annotation picking in Select mode.
pub(crate) fn attach_sheet_handlers(
    mut sheet: El,
    d: &Doc,
    page_idx: usize,
    orig_n: u32,
    rot: u8,
    pw: f32,
    ph: f32,
) -> El {
    let page_slot = orig_n.saturating_sub(1) as usize;
    let tool = d
        .pdf_annots
        .as_ref()
        .map(|a| a.tool)
        .unwrap_or(AnnotTool::Select);
    let doc_id = d.id;

    // Right-click on an annotation in Select mode selects it for quick recolor/delete.
    if tool == AnnotTool::Select {
        let has_annots = d
            .pdf_annots
            .as_ref()
            .is_some_and(|a| !a.page_annots(page_slot).is_empty());
        if has_annots {
            let page_pt = upright_page_pt(d, orig_n);
            sheet = sheet.on_secondary_press_local(move |s: &mut State, ev, tx| {
                let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                    tx.live_only();
                    return;
                };
                let disp = NormPoint::clamped(ev.x / pw.max(1.0), ev.y / ph.max(1.0));
                let norm = display_to_norm(disp, rot);
                let Some(ann) = d.pdf_annots.as_mut() else {
                    tx.live_only();
                    return;
                };
                if let Some(hit_idx) =
                    pick_annotation(ann.page_annots(page_slot), norm, SELECT_TOL_PT, page_pt)
                {
                    let hit_id = ann.page_annots(page_slot)[hit_idx].id;
                    ann.pending_selection = None;
                    ann.selected = Some((page_slot, hit_id));
                } else {
                    tx.live_only();
                }
            });
        }
        return sheet;
    }

    // Drawing / Eraser interaction overlay on top of the text layer.
    let page_pt = upright_page_pt(d, orig_n);
    let cursor = tool_cursor(d.pdf_annots.as_ref(), tool);
    let scale = d.pdf_scale;
    sheet = sheet.child(
        el().key(format!("pdf-annot-input-{page_idx}-{orig_n}-{rot}"))
            .size(pw, ph)
            .absolute(0.0, 0.0)
            .cursor(cursor)
            .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
                let disp = NormPoint::clamped(drag.x / pw.max(1.0), drag.y / ph.max(1.0));
                let norm = display_to_norm(disp, rot);
                match tool {
                    AnnotTool::Pen | AnnotTool::Highlighter => {
                        let highlighter = tool == AnnotTool::Highlighter;
                        let now = tx.clock();
                        let dwell = if highlighter {
                            shape::HIGHLIGHTER_HOLD_SECS
                        } else {
                            shape::PEN_HOLD_SECS
                        };
                        match drag.phase {
                            Phase::Down => {
                                let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                    return;
                                };
                                let size = PdfAnnotState::live_stroke_size(pw, ph, scale);
                                let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
                                ann.pending_selection = None;
                                ann.selected = None;
                                let color = if highlighter {
                                    ann.highlight_color
                                } else {
                                    ann.pen_color
                                };
                                let opacity = if highlighter {
                                    HIGHLIGHT_INK_OPACITY
                                } else {
                                    1.0
                                };
                                let width_pt = if highlighter {
                                    ann.highlighter_width_pt
                                } else {
                                    ann.pen_width_pt
                                };
                                let mut live = LiveStroke::begin(
                                    page_slot,
                                    rot,
                                    highlighter,
                                    color,
                                    opacity,
                                    width_pt,
                                    page_pt,
                                    size,
                                    norm,
                                );
                                live.shape = Some(shape::ShapeLiveState::new(norm, now));
                                ann.live_stroke = Some(live);
                                tx.wake_at_key(SHAPE_SNAP_WAKE, now + dwell);
                            }
                            Phase::Move => {
                                // Fast path: mutate GPU Pixels buffer in place, zero view rebuild!
                                if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) {
                                    let page_runs = d
                                        .pdf_runs
                                        .get(page_slot)
                                        .map(Vec::as_slice)
                                        .unwrap_or(&[]);
                                    if let Some(live) =
                                        d.pdf_annots.as_mut().and_then(|a| a.live_stroke.as_mut())
                                    {
                                        let is_snapped = live
                                            .shape
                                            .as_ref()
                                            .is_some_and(|st| st.snapped.is_some());
                                        if is_snapped {
                                            let width_pt = live.width_pt;
                                            let page_pt = live.upright_page_pt;
                                            if let Some(sn) =
                                                live.shape.as_mut().and_then(|st| st.snapped.as_mut())
                                            {
                                                sn.stroke_end = norm;
                                                match &mut sn.result {
                                                    shape::SnapResult::Shape(s_geom) => {
                                                        s_geom.reshape(norm, page_pt);
                                                    }
                                                    shape::SnapResult::TextHighlight { rects } => {
                                                        if let Some(updated) =
                                                            shape::reshape_highlighter_text(
                                                                sn.origin_start,
                                                                norm,
                                                                width_pt,
                                                                page_pt,
                                                                page_runs,
                                                            )
                                                        {
                                                            *rects = updated;
                                                        }
                                                    }
                                                }
                                            }
                                            live.render_snap_frame(now);
                                        } else {
                                            let _ = live.push_point(norm);
                                            if let Some(st) = live.shape.as_mut()
                                                && st.track_move(norm, now, live.upright_page_pt)
                                            {
                                                tx.wake_at_key(SHAPE_SNAP_WAKE, now + dwell);
                                            }
                                        }
                                    }
                                }
                                tx.live_only();
                            }
                            Phase::Up => {
                                tx.cancel_wake(SHAPE_SNAP_WAKE);
                                let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                    return;
                                };
                                let Some(ann) = d.pdf_annots.as_mut() else {
                                    return;
                                };
                                let Some(live) = ann.live_stroke.take() else {
                                    return;
                                };
                                if drag.cancelled || drag.escaped || live.points.is_empty() {
                                    return;
                                }
                                if let Some(snapped) = live.shape.and_then(|st| st.snapped) {
                                    match snapped.result {
                                        shape::SnapResult::TextHighlight { rects } => {
                                            ann.add_annotation(
                                                live.page_slot,
                                                live.color,
                                                HIGHLIGHT_OPACITY,
                                                AnnotKind::Markup {
                                                    kind: MarkupKind::Highlight,
                                                    rects,
                                                },
                                                live.upright_page_pt,
                                            );
                                        }
                                        shape::SnapResult::Shape(geom) => {
                                            let strokes = geom.to_strokes(live.upright_page_pt);
                                            ann.add_annotation(
                                                live.page_slot,
                                                live.color,
                                                live.opacity,
                                                AnnotKind::Ink {
                                                    highlighter: live.highlighter,
                                                    width_pt: live.width_pt,
                                                    strokes,
                                                },
                                                live.upright_page_pt,
                                            );
                                        }
                                    }
                                } else {
                                    let simplified = simplify_rdp(&live.points, RDP_EPSILON_NORM);
                                    ann.add_annotation(
                                        live.page_slot,
                                        live.color,
                                        live.opacity,
                                        AnnotKind::Ink {
                                            highlighter: live.highlighter,
                                            width_pt: live.width_pt,
                                            strokes: Box::new([simplified]),
                                        },
                                        live.upright_page_pt,
                                    );
                                }
                            }
                        }
                    }
                    AnnotTool::Eraser => match drag.phase {
                        Phase::Down | Phase::Move => {
                            let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                tx.live_only();
                                return;
                            };
                            let Some(ann) = d.pdf_annots.as_mut() else {
                                tx.live_only();
                                return;
                            };
                            let prev = if drag.phase == Phase::Move {
                                ann.erase_last_pt
                                    .filter(|&(slot, _)| slot == page_slot)
                                    .map_or(norm, |(_, p)| p)
                            } else {
                                norm
                            };
                            ann.erase_last_pt = Some((page_slot, norm));
                            let hits = pick_annotations_along_segment(
                                ann.page_annots(page_slot),
                                prev,
                                norm,
                                ERASER_TOL_PT,
                                page_pt,
                            );
                            if hits.is_empty() {
                                tx.live_only();
                                return;
                            }
                            let hides_markup = crate::pdf_raster::hides_markup();
                            let mut need_rebuild = false;
                            let mut cache = d.pdf_annot_overlays.borrow_mut();
                            for hit_id in hits {
                                if let Some(removed) = ann.remove_by_id(page_slot, hit_id, true) {
                                    cache.remove(hit_id);
                                    if hides_markup || !removed.in_base_raster {
                                        need_rebuild = true;
                                    }
                                }
                            }
                            if !need_rebuild {
                                tx.live_only();
                            }
                        }
                        Phase::Up => {
                            let need_clean = if let Some(ann) = s
                                .doc_mut()
                                .filter(|d| d.id == doc_id)
                                .and_then(|d| d.pdf_annots.as_mut())
                            {
                                ann.erase_last_pt = None;
                                ann.commit_erase_batch();
                                ann.clean_base_dirty && !crate::pdf_raster::hides_markup()
                            } else {
                                false
                            };
                            if need_clean {
                                ensure_clean_base(s, doc_id);
                            }
                        }
                    },
                    AnnotTool::Select => {}
                }
            }),
    );
    sheet
}

/// Overlay `El` builder using a unified GPU layer:
/// - Markup (`Highlight`/`Underline`/`StrikeOut`) mounts as crisp native GPU rectangles.
/// - `Ink` mounts as tight-bbox white-alpha `Pixels` masks tinted via `.pixels_tint(color)`,
///   so recoloring is O(1) GPU-side and erasing drops one lightweight element instantaneously.
/// - On Linux with Poppler `hides_markup()`, ALL markup/ink annotations render exclusively here;
///   otherwise already-baked `in_base_raster` annotations only draw the selection border.
pub(crate) fn render_page_overlays(
    mut sheet: El,
    d: &Doc,
    page_slot: usize,
    orig_n: u32,
    rot: u8,
    pw: f32,
    ph: f32,
) -> El {
    let Some(ann) = d.pdf_annots.as_ref() else {
        return sheet;
    };
    let render_all = crate::pdf_raster::hides_markup();
    let selected_id = ann
        .selected
        .filter(|&(slot, _)| slot == page_slot)
        .map(|(_, id)| id);
    let page_pt = upright_page_pt(d, orig_n);
    let mut cache = d.pdf_annot_overlays.borrow_mut();

    // Live highlights use translucent primitives. Saved PDFs retain vector
    // Multiply appearance streams.
    let mut normal_nodes: Vec<El> = Vec::new();
    let mut sel_nodes: Vec<El> = Vec::new();

    for a in ann.page_annots(page_slot) {
        let is_selected = selected_id == Some(a.id);
        if render_all || !a.in_base_raster {
            match &a.kind {
                AnnotKind::Markup { kind, rects } => match kind {
                    MarkupKind::Highlight => {
                        let live_alpha = (a.opacity * 0.62).clamp(0.24, 0.40);
                        let c = a.color.to_rune(live_alpha);
                        for (i, &r) in rects.iter().enumerate() {
                            let dr = norm_rect_to_display(r, rot);
                            normal_nodes.push(
                                el().key(format!("pa-m-{}-{i}", a.id))
                                    .size((dr.w * pw).max(1.0), (dr.h * ph).max(1.0))
                                    .absolute(dr.x * pw, dr.y * ph)
                                    .fill(c)
                                    .inert(),
                            );
                        }
                    }
                    MarkupKind::Underline => {
                        let c = a.color.to_rune(0.95);
                        for (i, &r) in rects.iter().enumerate() {
                            let thickness = (r.h * 0.11).clamp(0.0018, 0.012);
                            let line = PdfRect::clamped(
                                r.x,
                                (r.y + r.h - thickness * 1.4).max(r.y),
                                r.x + r.w,
                                (r.y + r.h - thickness * 0.4).min(1.0),
                            );
                            let dr = norm_rect_to_display(line, rot);
                            normal_nodes.push(
                                el().key(format!("pa-m-{}-{i}", a.id))
                                    .size((dr.w * pw).max(1.0), (dr.h * ph).max(1.0))
                                    .absolute(dr.x * pw, dr.y * ph)
                                    .fill(c)
                                    .inert(),
                            );
                        }
                    }
                    MarkupKind::StrikeOut => {
                        let c = a.color.to_rune(0.95);
                        for (i, &r) in rects.iter().enumerate() {
                            let thickness = (r.h * 0.10).clamp(0.0018, 0.012);
                            let mid = r.y + r.h * 0.5;
                            let line = PdfRect::clamped(
                                r.x,
                                mid - thickness * 0.5,
                                r.x + r.w,
                                mid + thickness * 0.5,
                            );
                            let dr = norm_rect_to_display(line, rot);
                            normal_nodes.push(
                                el().key(format!("pa-m-{}-{i}", a.id))
                                    .size((dr.w * pw).max(1.0), (dr.h * ph).max(1.0))
                                    .absolute(dr.x * pw, dr.y * ph)
                                    .fill(c)
                                    .inert(),
                            );
                        }
                    }
                },
                AnnotKind::Ink { highlighter, .. } => {
                    if let Some((px, dr)) = cache.stroke_mask(a, rot, pw, ph, d.pdf_scale, page_pt) {
                        let x = dr.x * pw;
                        let y = dr.y * ph;
                        let w = (dr.w * pw).max(1.0);
                        let h = (dr.h * ph).max(1.0);
                        let tint_alpha = if *highlighter {
                            (a.opacity * 0.68).clamp(0.22, 0.38)
                        } else {
                            a.opacity
                        };
                        normal_nodes.push(
                            el().key(format!("pa-i-{}", a.id))
                                .size(w, h)
                                .absolute(x, y)
                                .pixels_fit(&px, SurfaceFit::Fit)
                                .pixels_tint(a.color.to_rune(tint_alpha))
                                .inert(),
                        );
                    }
                }
            }
        }
        if is_selected {
            let dr = norm_rect_to_display(a.bbox, rot);
            let pad = 3.0;
            sel_nodes.push(
                el().key(format!("pa-sel-{}", a.id))
                    .size((dr.w * pw + pad * 2.0).max(6.0), (dr.h * ph + pad * 2.0).max(6.0))
                    .absolute(dr.x * pw - pad, dr.y * ph - pad)
                    .radius(3.0)
                    .border(1.5, color("#1f4bffd9"))
                    .inert(),
            );
        }
    }
    drop(cache);

    for node in normal_nodes {
        sheet = sheet.child(node);
    }
    for node in sel_nodes {
        sheet = sheet.child(node);
    }

    if let Some(live) = ann.live_stroke.as_ref()
        && live.page_slot == page_slot
    {
        let mut live_el = el()
            .key(format!("pdf-ann-live-{orig_n}"))
            .size(pw, ph)
            .pixels_fit(&live.px, SurfaceFit::Fit)
            .absolute(0.0, 0.0)
            .inert();
        if live.highlighter {
            live_el = live_el.opacity(0.68);
        }
        sheet = sheet.child(live_el);
    }
    sheet
}

/// Maximum number of per-stroke tight-bbox alpha masks cached per open document.
pub(crate) const MAX_CACHED_STROKES: usize = 256;

struct CachedStroke {
    px: rune::Pixels,
    rect: PdfRect,
    ui_rot: u8,
    px_per_pt: f32,
    capped: bool,
}

/// Interior-mutable LRU cache of per-stroke tight-bbox white-alpha GPU masks owned by `Doc`.
/// Recoloring never invalidates a mask (tinted on the GPU via `.pixels_tint`), and erasing
/// simply drops the entry in O(1).
#[derive(Default)]
pub struct OverlayCache {
    strokes: std::collections::HashMap<u64, CachedStroke>,
    lru: std::collections::VecDeque<u64>,
}

impl OverlayCache {
    #[allow(clippy::too_many_arguments)]
    pub fn stroke_mask(
        &mut self,
        a: &super::Annotation,
        ui_rot: u8,
        pw: f32,
        ph: f32,
        scale: f32,
        upright_page_pt: (f32, f32),
    ) -> Option<(rune::Pixels, PdfRect)> {
        let AnnotKind::Ink {
            width_pt, strokes, ..
        } = &a.kind
        else {
            return None;
        };
        let rot = ui_rot % 4;
        let pt_denom = if rot % 2 == 1 {
            upright_page_pt.1
        } else {
            upright_page_pt.0
        }
        .max(1.0);
        let px_per_pt = (pw.max(1.0) * scale.clamp(1.0, 2.5)) / pt_denom;
        if let Some(entry) = self.strokes.get(&a.id)
            && entry.ui_rot == rot
            && (px_per_pt <= entry.px_per_pt * 1.15 || entry.capped)
            && px_per_pt >= entry.px_per_pt * 0.45
        {
            self.lru.retain(|&id| id != a.id);
            self.lru.push_back(a.id);
            return Some((entry.px.clone(), entry.rect));
        }
        let (rect, mw, mh, rgba, capped) = super::raster::raster_ink_mask(
            strokes,
            *width_pt,
            rot,
            pw,
            ph,
            scale,
            upright_page_pt,
        )?;
        let px = rune::Pixels::from_rgba(mw, mh, rgba);
        self.strokes.insert(
            a.id,
            CachedStroke {
                px: px.clone(),
                rect,
                ui_rot: rot,
                px_per_pt,
                capped,
            },
        );
        self.lru.retain(|&id| id != a.id);
        self.lru.push_back(a.id);
        while self.strokes.len() > MAX_CACHED_STROKES {
            if let Some(evict) = self.lru.pop_front() {
                self.strokes.remove(&evict);
            } else {
                break;
            }
        }
        Some((px, rect))
    }

    pub fn remove(&mut self, id: u64) {
        self.strokes.remove(&id);
        self.lru.retain(|&k| k != id);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.strokes.len()
    }

    pub fn clear(&mut self) {
        self.strokes.clear();
        self.lru.clear();
    }
}

fn swatch_btn(key: String, label: &str, c: AnnotColor, active: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .help(label)
        .help_delay(0.35)
        .focusable(true)
        .keeps_text_selection()
        .cursor(Cursor::Pointer)
        .size(24.0, 24.0)
        .center()
        .radius(12.0)
        .border(
            if active { 2.0 } else { 1.0 },
            if active { t.accent } else { rune::Color::TRANSPARENT },
        )
        .press_scale(0.92)
        .press_motion(ease(0.09), ease(0.16))
        .child(
            el().size(15.0, 15.0)
                .radius(8.0)
                .fill(c.to_rune(1.0))
                .border(1.0, if t.light { color("#00000028") } else { color("#ffffff30") }),
        )
}

fn width_btn(key: String, label: &str, dot_px: f32, active: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .help(label)
        .help_delay(0.35)
        .focusable(true)
        .keeps_text_selection()
        .cursor(Cursor::Pointer)
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .fill(if active { t.active_bg } else { rune::Color::TRANSPARENT })
        .hover(t.hover)
        .child(
            el().size(dot_px, dot_px)
                .radius(dot_px * 0.5)
                .fill(if active { t.ink } else { t.soft }),
        )
}

/// Exact primary-axis length of the floating annotation pill (matches rendered child widths/heights).
pub(crate) fn bar_length(tool: AnnotTool) -> f32 {
    // padding(2) + grip + div + 4 tools(30*4 + 2*3) + div + undo/redo(30*2 + 2) + div + close(26)
    let mut parts: Vec<f32> = vec![
        GRIP_SIZE,
        1.0,
        4.0 * 30.0 + 3.0 * 2.0,
    ];
    if tool != AnnotTool::Eraser {
        let n = match tool {
            AnnotTool::Pen => PEN_COLORS.len(),
            _ => HIGHLIGHT_COLORS.len(),
        } as f32;
        parts.push(1.0);
        parts.push(n * 24.0 + (n - 1.0) * 3.0);
    }
    if matches!(tool, AnnotTool::Pen | AnnotTool::Highlighter) {
        parts.push(1.0);
        parts.push(3.0 * 26.0 + 2.0 * 2.0);
    }
    parts.push(1.0);
    parts.push(2.0 * 30.0 + 2.0);
    parts.push(1.0);
    parts.push(26.0);
    BAR_PAD * 2.0 + parts.iter().sum::<f32>() + (parts.len().saturating_sub(1) as f32) * BAR_GAP
}

/// Exact `(width, height)` of the floating pill for a given dock orientation and tool.
pub(crate) fn bar_size(dock: DockEdge, tool: AnnotTool) -> [f32; 2] {
    let len = bar_length(tool);
    if dock.is_vertical() {
        [BAR_THICKNESS, len]
    } else {
        [len, BAR_THICKNESS]
    }
}

/// Anchored stage-local center `[cx, cy]` for each of the four dock edges.
pub(crate) fn dock_center(dock: DockEdge, stage_w: f32, stage_h: f32) -> [f32; 2] {
    let half_t = BAR_THICKNESS * 0.5;
    match dock {
        DockEdge::Top => [stage_w * 0.5, BAR_INSET + half_t],
        DockEdge::Bottom => [stage_w * 0.5, (stage_h - BAR_INSET - half_t).max(BAR_INSET + half_t)],
        DockEdge::Left => [BAR_INSET + half_t, stage_h * 0.5],
        DockEdge::Right => [(stage_w - BAR_INSET - half_t).max(BAR_INSET + half_t), stage_h * 0.5],
    }
}

/// Pick the nearest of the 4 dock edges using generous edge-proximity bands
/// (matching Apple Notes / GoodNotes) and hysteresis toward `current` in the middle
/// so the drop-zone indicator feels decisive and never flickers.
pub(crate) fn nearest_dock_edge(
    center: [f32; 2],
    stage_w: f32,
    stage_h: f32,
    current: DockEdge,
) -> DockEdge {
    let sw = stage_w.max(1.0);
    let sh = stage_h.max(1.0);
    let nx = (center[0] / sw).clamp(0.0, 1.0);
    let ny = (center[1] / sh).clamp(0.0, 1.0);

    // Clear edge-band zones win immediately.
    let in_top = ny <= 0.22;
    let in_bottom = ny >= 0.78;
    let in_left = nx <= 0.20;
    let in_right = nx >= 0.80;
    match (in_top, in_bottom, in_left, in_right) {
        (true, false, false, false) => return DockEdge::Top,
        (false, true, false, false) => return DockEdge::Bottom,
        (false, false, true, false) => return DockEdge::Left,
        (false, false, false, true) => return DockEdge::Right,
        _ => {}
    }

    // In the open center or corners, compare aspect-normalized distance with hysteresis.
    let mut best = current;
    let mut best_score = f32::INFINITY;
    for edge in DockEdge::ALL {
        let a = dock_center(edge, sw, sh);
        let dx = (center[0] - a[0]) / sw;
        let dy = (center[1] - a[1]) / sh;
        let mut score = (dx * dx + dy * dy).sqrt();
        if edge == current {
            score *= BAR_SNAP_HYSTERESIS;
        }
        if score < best_score {
            best_score = score;
            best = edge;
        }
    }
    best
}

/// Project a dragged bar center forward by velocity so a quick flick toward an edge
/// snaps effortlessly to that side (matching iPadOS PencilKit / GoodNotes).
pub(crate) fn project_flick_center(center: [f32; 2], velocity: [f32; 2]) -> [f32; 2] {
    [
        center[0] + velocity[0] * FLICK_PROJECTION_SECS,
        center[1] + velocity[1] * FLICK_PROJECTION_SECS,
    ]
}

/// Compute the continuous pointer anchor and inner pill offset during a drag.
///
/// The outer anchor always follows the pointer (`start_center + grab_offset + [dx, dy]`)
/// with zero discontinuity when `collapsed` flips `false -> true`. The inner pill shifts
/// its offset from `(-grab_offset - half)` to `(-21, -21)` on the same spring as its size
/// shrink, so the pill gathers smoothly under the cursor with zero teleport.
pub(crate) fn drag_bar_geometry(
    origin_dock: DockEdge,
    tool: AnnotTool,
    start_center: [f32; 2],
    grab_offset: [f32; 2],
    dx: f32,
    dy: f32,
    collapsed: bool,
    stage_w: f32,
    stage_h: f32,
) -> ([f32; 2], [f32; 2], [f32; 2]) {
    let half_orb = BAR_THICKNESS * 0.5;
    let margin = half_orb + 8.0;
    let anchor = [
        (start_center[0] + grab_offset[0] + dx).clamp(margin, (stage_w - margin).max(margin)),
        (start_center[1] + grab_offset[1] + dy).clamp(margin, (stage_h - margin).max(margin)),
    ];
    if collapsed {
        (anchor, [BAR_THICKNESS, BAR_THICKNESS], [-half_orb, -half_orb])
    } else {
        let sz = bar_size(origin_dock, tool);
        (
            anchor,
            sz,
            [-grab_offset[0] - sz[0] * 0.5, -grab_offset[1] - sz[1] * 0.5],
        )
    }
}

pub(crate) fn handle_bar_drag(
    s: &mut State,
    doc_id: u64,
    drag: &mut Drag,
    stage_w: f32,
    stage_h: f32,
    tx: &mut Tx,
) {
    let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
        return;
    };
    let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
    let now = tx.clock();
    match drag.phase {
        Phase::Down => {
            let start = dock_center(ann.bar_dock, stage_w, stage_h);
            // Always attached to the persistent outer pill, so local center is always `(w/2, h/2)`.
            let grab_offset = [drag.start_x - drag.w * 0.5, drag.start_y - drag.h * 0.5];
            let (anchor, _, _) = drag_bar_geometry(
                ann.bar_dock,
                ann.tool,
                start,
                grab_offset,
                0.0,
                0.0,
                false,
                stage_w,
                stage_h,
            );
            ann.bar_drag = Some(BarDrag {
                origin_dock: ann.bar_dock,
                start_center: start,
                grab_offset,
                current_anchor: anchor,
                started: false,
                collapsed: false,
                velocity: [0.0, 0.0],
                last_time: now,
                snap_target: ann.bar_dock,
            });
            // Do NOT show drop zone, change cursor, or animate on a plain click.
            tx.live_only();
        }
        Phase::Move => {
            // IMPORTANT: Rune's `invoke_drag` automatically sets `Commit::Instant` on every
            // `Phase::Move`, and `queue::merge` ORs `snaps` across same-frame events. Clearing
            // it here with `tx.animated()` ensures a `Phase::Move` + `Phase::Up` arriving in the
            // same frame can NEVER suppress the release spring animation (while `offset_motion`
            // stays `Anim::INSTANT` on the bar anchor itself so dragging tracks 1:1 with 0 lag).
            tx.animated();
            let mut changed = false;
            if let Some(bd) = ann.bar_drag.as_mut() {
                let dist = drag.dx.hypot(drag.dy);
                if !bd.started {
                    if dist < BAR_DRAG_THRESHOLD {
                        tx.live_only();
                        return;
                    }
                    bd.started = true;
                    bd.last_time = now;
                    tx.set_cursor(Some(Cursor::Grabbing));
                }
                changed = true;
                if !bd.collapsed && dist >= BAR_COLLAPSE_THRESHOLD {
                    bd.collapsed = true;
                }
                let prev = bd.current_anchor;
                let (anchor, _, _) = drag_bar_geometry(
                    bd.origin_dock,
                    ann.tool,
                    bd.start_center,
                    bd.grab_offset,
                    drag.dx,
                    drag.dy,
                    bd.collapsed,
                    stage_w,
                    stage_h,
                );
                let dt = (now - bd.last_time) as f32;
                if dt > 0.002 && dt < 0.2 {
                    let inst_vx = (anchor[0] - prev[0]) / dt;
                    let inst_vy = (anchor[1] - prev[1]) / dt;
                    bd.velocity = [
                        bd.velocity[0] * 0.45 + inst_vx * 0.55,
                        bd.velocity[1] * 0.45 + inst_vy * 0.55,
                    ];
                } else if dt >= 0.2 {
                    bd.velocity = [0.0, 0.0];
                }
                bd.last_time = now;
                bd.current_anchor = anchor;
                bd.snap_target = nearest_dock_edge(anchor, stage_w, stage_h, bd.snap_target);
            }
            if !changed {
                tx.live_only();
            }
        }
        Phase::Up => {
            if let Some(bd) = ann.bar_drag.take() {
                if !bd.started {
                    // Plain click on empty pill area — zero flash, zero animation!
                    tx.live_only();
                    return;
                }
                tx.set_cursor(None);
                if !drag.cancelled && !drag.escaped {
                    // If the user paused briefly before letting go, drop stale flick momentum.
                    let stale = (now - bd.last_time) > 0.12;
                    let vel = if stale { [0.0, 0.0] } else { bd.velocity };
                    let projected = project_flick_center(bd.current_anchor, vel);
                    ann.bar_dock = nearest_dock_edge(projected, stage_w, stage_h, bd.snap_target);
                }
                tx.animated();
            } else {
                tx.live_only();
            }
        }
    }
}

fn bar_divider(vertical: bool, t: &Theme) -> El {
    if vertical {
        el().w(18.0).h(1.0).fill(t.line)
    } else {
        t.vdivider(18.0)
    }
}

/// Build the floating, draggable, Apple Notes / PencilKit-style snapping toolbar.
///
/// While dragged past `BAR_COLLAPSE_THRESHOLD`, the bar smoothly collapses into a
/// compact `42×42` circular orb centered right under the cursor (showing the active
/// tool and ink swatch), a calm drop-zone capsule previews the horizontal or vertical
/// edge target, and on release the orb glides to that edge and blooms open into the
/// matching orientation.
pub(crate) fn floating_toolbar(
    _s: &State,
    d: &Doc,
    t: &Theme,
    ic: &Icons,
    origin_x: f32,
    origin_y: f32,
    stage_w: f32,
    stage_h: f32,
) -> Vec<El> {
    let ann = d.pdf_annots.as_ref();
    let tool = ann.map(|a| a.tool).unwrap_or(AnnotTool::Select);
    let rest_dock = ann.map(|a| a.bar_dock).unwrap_or(DockEdge::Top);
    let bar_drag = ann.and_then(|a| a.bar_drag).filter(|bd| bd.started);
    let is_dragging = bar_drag.is_some();
    let is_collapsed = bar_drag.is_some_and(|bd| bd.collapsed);
    let visual_dock = bar_drag.map_or(rest_dock, |bd| bd.origin_dock);
    let vertical = visual_dock.is_vertical();
    let (anchor, [bw, bh], [pill_ox, pill_oy]) = if let Some(bd) = bar_drag {
        let sz = if bd.collapsed {
            [BAR_THICKNESS, BAR_THICKNESS]
        } else {
            bar_size(bd.origin_dock, tool)
        };
        let off = if bd.collapsed {
            [-BAR_THICKNESS * 0.5, -BAR_THICKNESS * 0.5]
        } else {
            [-bd.grab_offset[0] - sz[0] * 0.5, -bd.grab_offset[1] - sz[1] * 0.5]
        };
        (bd.current_anchor, sz, off)
    } else {
        let sz = bar_size(rest_dock, tool);
        (
            dock_center(rest_dock, stage_w, stage_h),
            sz,
            [-sz[0] * 0.5, -sz[1] * 0.5],
        )
    };
    // Fit the longest pen strip into a short window or a narrow sidebar split.
    // Scale the hit targets and the drop preview together with the visual pill.
    let fit_scale = |w: f32, h: f32| {
        ((stage_w - 16.) / w).min((stage_h - 16.) / h).clamp(0.1, 1.)
    };
    let cx = origin_x + anchor[0];
    let cy = origin_y + anchor[1];

    let hl_color = ann.map(|a| a.highlight_color).unwrap_or(HIGHLIGHT_COLORS[0].1);
    let pen_color = ann.map(|a| a.pen_color).unwrap_or(PEN_COLORS[1].1);
    let pen_w = ann.map(|a| a.pen_width_pt).unwrap_or(PEN_WIDTHS[1].1);
    let hl_w = ann
        .map(|a| a.highlighter_width_pt)
        .unwrap_or(HIGHLIGHTER_WIDTHS[1].1);
    let can_undo = ann.is_some_and(|a| !a.undo.is_empty());
    let can_redo = ann.is_some_and(|a| !a.redo.is_empty());
    let doc_id = d.id;

    let mut out = Vec::with_capacity(2);
    if let Some(bd) = bar_drag {
        let [zw, zh] = bar_size(bd.snap_target, tool);
        let fit = fit_scale(zw, zh);
        let (zw, zh) = (zw * fit, zh * fit);
        let zc = dock_center(bd.snap_target, stage_w, stage_h);
        let zx = origin_x + (zc[0] - zw * 0.5).clamp(8.0, (stage_w - zw - 8.0).max(8.0));
        let zy = origin_y + (zc[1] - zh * 0.5).clamp(8.0, (stage_h - zh - 8.0).max(8.0));
        let ghost = el()
            .key("pdf-annot-snap-zone")
            .size(zw, zh)
            .radius(BAR_THICKNESS * 0.5)
            .fill(if t.light {
                color("#0f111a0e")
            } else {
                color("#ffffff16")
            })
            .border(1.5, t.accent)
            .opacity(if is_collapsed { 0.88 } else { 0.65 })
            .absolute(0.0, 0.0)
            .offset(zx, zy)
            .animated_changes()
            .frame_motion(Curve::Spring(Spring::new(0.26, 0.08)))
            .offset_motion(Curve::Spring(Spring::new(0.26, 0.08)))
            .transition(Transition::opacity().combined(Transition::scale(0.92)))
            .transition_motion(ease(0.12), ease(0.09))
            .inert();
        out.push(ghost);
    }

    let orient = |gap: f32| {
        if vertical {
            col().center().gap(gap)
        } else {
            row().center_y().gap(gap)
        }
    };

    let active_ink_color = match tool {
        AnnotTool::Pen => Some(pen_color),
        AnnotTool::Highlighter => Some(hl_color),
        _ => None,
    };

    let content = if is_collapsed {
        let tool_icon = match tool {
            AnnotTool::Select => &ic.pointer,
            AnnotTool::Pen => &ic.pen,
            AnnotTool::Highlighter => &ic.highlighter,
            AnnotTool::Eraser => &ic.eraser,
        };
        let mut orb = el()
            .key("pdf-annot-orb")
            .size(BAR_THICKNESS, BAR_THICKNESS)
            .center()
            .child(t.icon(tool_icon, 19.0, t.ink));
        if let Some(ink_c) = active_ink_color {
            orb = orb.child(
                el().size(9.0, 9.0)
                    .radius(4.5)
                    .fill(ink_c.to_rune(1.0))
                    .border(1.5, t.stage)
                    .absolute(BAR_THICKNESS - 15.5, BAR_THICKNESS - 15.5),
            );
        }
        orb
    } else {
        // Pure visual handle: pointer drags bubble directly to the persistent outer
        // `pdf-annot-toolbar` so collapsing/unmounting the strip never cancels the drag.
        let grip = row()
            .key("pdf-annot-grip")
            .help("Drag to dock (top, bottom, left, right)")
            .help_delay(0.45)
            .size(
                if vertical { 30.0 } else { GRIP_SIZE },
                if vertical { GRIP_SIZE } else { 30.0 },
            )
            .center()
            .radius(BAR_THICKNESS * 0.5)
            .hover(t.hover)
            .cursor(if is_dragging {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .child(
                t.icon(&ic.grip, 14.0, if is_dragging { t.accent } else { t.soft })
                    .rotate(if vertical {
                        std::f32::consts::FRAC_PI_2
                    } else {
                        0.0
                    }),
            );

        let tools = orient(2.0)
            .child(
                t.icon_btn(
                    "ann-select",
                    "Select & highlight text (V)",
                    &ic.pointer,
                    tool == AnnotTool::Select,
                )
                .size(30.0, 30.0)
                .on_press(|s: &mut State| set_tool(s, AnnotTool::Select)),
            )
            .child(
                t.icon_btn("ann-pen", "Draw with pen (P)", &ic.pen, tool == AnnotTool::Pen)
                    .size(30.0, 30.0)
                    .on_press(|s: &mut State| set_tool(s, AnnotTool::Pen)),
            )
            .child(
                t.icon_btn(
                    "ann-hl",
                    "Highlighter brush (H)",
                    &ic.highlighter,
                    tool == AnnotTool::Highlighter,
                )
                .size(30.0, 30.0)
                .on_press(|s: &mut State| set_tool(s, AnnotTool::Highlighter)),
            )
            .child(
                t.icon_btn(
                    "ann-eraser",
                    "Erase stroke or highlight (E)",
                    &ic.eraser,
                    tool == AnnotTool::Eraser,
                )
                .size(30.0, 30.0)
                .on_press(|s: &mut State| set_tool(s, AnnotTool::Eraser)),
            );

        let mut swatches = orient(3.0);
        let palette: &[(&str, AnnotColor)] = match tool {
            AnnotTool::Pen => PEN_COLORS,
            _ => HIGHLIGHT_COLORS,
        };
        let active_c = match tool {
            AnnotTool::Pen => pen_color,
            _ => hl_color,
        };
        if tool != AnnotTool::Eraser {
            for (i, (name, c)) in palette.iter().enumerate() {
                let c = *c;
                let is_pen = tool == AnnotTool::Pen;
                swatches = swatches.child(
                    swatch_btn(format!("ann-c-{i}"), name, c, c == active_c, t).on_press(
                        move |s: &mut State| {
                            if let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
                                let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
                                if is_pen {
                                    ann.pen_color = c;
                                } else {
                                    ann.highlight_color = c;
                                }
                            }
                        },
                    ),
                );
            }
        }

        let mut widths = orient(2.0);
        if matches!(tool, AnnotTool::Pen | AnnotTool::Highlighter) {
            let presets = if tool == AnnotTool::Highlighter {
                HIGHLIGHTER_WIDTHS
            } else {
                PEN_WIDTHS
            };
            let active_w = if tool == AnnotTool::Highlighter {
                hl_w
            } else {
                pen_w
            };
            let is_hl = tool == AnnotTool::Highlighter;
            for (i, ((name, w_pt), dot)) in presets.iter().zip([5.0, 9.0, 13.0]).enumerate() {
                let w_pt = *w_pt;
                widths = widths.child(
                    width_btn(format!("ann-w-{i}"), name, dot, (active_w - w_pt).abs() < 0.1, t)
                        .on_press(move |s: &mut State| {
                            if let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
                                let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
                                if is_hl {
                                    ann.highlighter_width_pt = w_pt;
                                } else {
                                    ann.pen_width_pt = w_pt;
                                }
                            }
                        }),
                );
            }
        }

        let undo_redo = orient(2.0)
            .child(
                t.icon_btn("ann-undo", "Undo (Ctrl+Z)", &ic.undo, false)
                    .size(30.0, 30.0)
                    .disabled(!can_undo)
                    .opacity(if can_undo { 1.0 } else { 0.35 })
                    .on_press(|s: &mut State| {
                        let Some(id) = s.doc().map(|d| d.id) else {
                            return;
                        };
                        let need_clean = s
                            .doc_mut()
                            .and_then(|d| d.pdf_annots.as_mut())
                            .is_some_and(|a| a.undo() && a.clean_base_dirty);
                        if need_clean {
                            ensure_clean_base(s, id);
                        }
                    }),
            )
            .child(
                t.icon_btn("ann-redo", "Redo (Ctrl+Shift+Z)", &ic.redo, false)
                    .size(30.0, 30.0)
                    .disabled(!can_redo)
                    .opacity(if can_redo { 1.0 } else { 0.35 })
                    .on_press(|s: &mut State| {
                        let Some(id) = s.doc().map(|d| d.id) else {
                            return;
                        };
                        let need_clean = s
                            .doc_mut()
                            .and_then(|d| d.pdf_annots.as_mut())
                            .is_some_and(|a| a.redo() && a.clean_base_dirty);
                        if need_clean {
                            ensure_clean_base(s, id);
                        }
                    }),
            );

        let close_btn = t
            .icon_btn("ann-close", "Close annotate bar (A)", &ic.x, false)
            .size(26.0, 26.0)
            .on_press(toggle_toolbar);

        let mut strip = orient(BAR_GAP)
            .key(if vertical {
                "pdf-annot-strip-v"
            } else {
                "pdf-annot-strip-h"
            })
            .padding(BAR_PAD)
            .child(grip)
            .child(bar_divider(vertical, t))
            .child(tools);

        if tool != AnnotTool::Eraser {
            strip = strip.child(bar_divider(vertical, t)).child(swatches);
        }
        if matches!(tool, AnnotTool::Pen | AnnotTool::Highlighter) {
            strip = strip.child(bar_divider(vertical, t)).child(widths);
        }
        strip
            .child(bar_divider(vertical, t))
            .child(undo_redo)
            .child(bar_divider(vertical, t))
            .child(close_btn)
    };

    // Use the exact same spring on release for outer anchor + inner pill size/offset
    // so `grab_offset` cancels identically at every frame with zero jump.
    let settle_spring = Curve::Spring(Spring::new(0.32, 0.085));
    let morph_spring = if is_collapsed {
        Curve::Spring(Spring::new(0.26, 0.085))
    } else {
        settle_spring
    };
    let border_color = if is_collapsed {
        active_ink_color.map_or(t.accent, |c| c.to_rune(0.85))
    } else if is_dragging {
        t.soft
    } else {
        t.edge
    };

    let pill = el()
        .key("pdf-annot-toolbar")
        .absolute(0.0, 0.0)
        .offset(pill_ox, pill_oy)
        .size(bw, bh)
        .center()
        .radius(BAR_THICKNESS * 0.5)
        .fill(t.stage)
        .border(if is_collapsed { 1.5 } else { 1.0 }, border_color)
        .shadow(
            if is_dragging { 14.0 } else { 6.0 },
            if is_dragging { 34.0 } else { 20.0 },
            color(if is_dragging { "#00000050" } else { "#00000032" }),
        )
        .scale(if is_collapsed {
            1.06
        } else {
            fit_scale(bw, bh) * if is_dragging { 1.03 } else { 1.0 }
        })
        .cursor(if is_dragging {
            Cursor::Grabbing
        } else {
            Cursor::Default
        })
        .animated_changes()
        .frame_motion(morph_spring)
        .offset_motion(morph_spring)
        .scale_motion(Curve::Spring(Spring::new(0.24, 0.09)))
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            handle_bar_drag(s, doc_id, drag, stage_w, stage_h, tx);
        })
        .child(
            el().key("pdf-annot-content-clip")
                .size(bw, bh)
                .center()
                .clip_rounded(BAR_THICKNESS * 0.5)
                .frame_motion(morph_spring)
                .child(content),
        );

    // Outer anchor always tracks the pointer directly while dragging (no jump at
    // collapse!). On release it glides to the snapped dock center on `settle_spring`.
    let positioned = el()
        .key("pdf-annot-bar-pos")
        .absolute(0.0, 0.0)
        .size(0.0, 0.0)
        .offset(cx, cy)
        .animated_changes()
        .offset_motion(if is_dragging {
            Anim::INSTANT
        } else {
            Anim::new(settle_spring)
        })
        .child(pill);
    out.push(positioned);
    out
}

/// Compute the root-local `(left, top)` for a floating highlight/edit bar so it sits
/// directly above the target selection/annotation rect (flipping below when there isn't
/// room above, and clamping cleanly inside the visible viewport).
pub(crate) fn floating_bar_pos(
    target_rect: [f32; 4], // [x, y, w, h] in root-local coordinates
    bar_size: [f32; 2],    // [bw, bh]
    viewport_x: f32,
    viewport_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    top_clearance: f32,
) -> [f32; 2] {
    let margin = 10.0;
    let gap = 8.0;
    let [tx, ty, tw, th] = target_rect;
    let [bw, bh] = bar_size;
    let min_x = viewport_x + margin;
    let max_x = (viewport_x + viewport_w - bw - margin).max(min_x);
    let min_y = viewport_y + top_clearance;
    let max_y = (viewport_y + viewport_h - bh - margin).max(min_y);
    let x = (tx + (tw - bw) * 0.5).clamp(min_x, max_x);
    let above_y = ty - bh - gap;
    let below_y = ty + th + gap;
    let y = if above_y >= min_y {
        above_y
    } else if below_y + bh <= viewport_y + viewport_h - margin {
        below_y
    } else {
        min_y
    }
    .clamp(min_y, max_y);
    [x, y]
}

/// Union bounding box of a non-empty list of normalized upright `PdfRect`s.
fn union_pdf_rects(rects: &[PdfRect]) -> Option<PdfRect> {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for r in rects {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    (x0.is_finite()).then(|| PdfRect::clamped(x0, y0, x1, y1))
}

/// Resolve the root-local `[x, y, w, h]` rectangle of the pending text selection or
/// currently selected annotation so its floating picker can anchor directly to it.
pub(crate) fn floating_target_rect(
    d: &Doc,
    origin_x: f32,
    origin_y: f32,
    stage_w: f32,
    stage_h: f32,
) -> Option<[f32; 4]> {
    let ann = d.pdf_annots.as_ref()?;
    let (page_idx, norm_rect) = if let Some(sel) = ann.pending_selection.as_ref()
        && ann.tool == AnnotTool::Select
        && !sel.rects.is_empty()
    {
        (sel.page_idx, union_pdf_rects(&sel.rects)?)
    } else if let Some((slot, target)) = ann.selected_annot() {
        let orig_n = slot as u32 + 1;
        let idx = d.data.pages.iter().position(|&(n, _)| n == orig_n)?;
        (idx, target.bbox)
    } else {
        return None;
    };
    let &(orig_n, rot) = d.data.pages.get(page_idx)?;
    let offsets = crate::pdf_view::page_top_offsets(d, stage_w, stage_h);
    let &(page_top, _) = offsets.get(page_idx)?;
    let (pw, ph) = crate::pdf_view::page_dimensions(d, orig_n, rot, stage_w, stage_h);
    let stack_w = crate::pdf_view::stack_width(d);
    let sheet_x = origin_x + (stack_w - pw) * 0.5 - d.pdf_scroll[0];
    let sheet_y = origin_y + page_top - d.pdf_scroll[1];
    let dr = super::norm_rect_to_display(norm_rect, rot);
    Some([sheet_x + dr.x * pw, sheet_y + dr.y * ph, dr.w * pw, dr.h * ph])
}

/// Floating quick-picker bar shown when the user selects PDF text.
pub(crate) fn selection_picker(d: &Doc, t: &Theme, ic: &Icons) -> Option<El> {
    let ann = d.pdf_annots.as_ref()?;
    let sel = ann.pending_selection.as_ref()?;
    if ann.tool != AnnotTool::Select || sel.rects.is_empty() {
        return None;
    }
    let mut bar = row()
        .key("pdf-sel-picker")
        .h(38.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(10.0)
        .fill(t.stage)
        .border(1.0, t.edge)
        .shadow(6.0, 22.0, color("#00000038"));

    for (i, (name, c)) in HIGHLIGHT_COLORS.iter().enumerate() {
        let c = *c;
        bar = bar.child(
            swatch_btn(
                format!("sel-hl-{i}"),
                &format!("Highlight {name}"),
                c,
                false,
                t,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                apply_pending_markup(s, MarkupKind::Highlight, c, tx);
            }),
        );
    }
    bar = bar
        .child(t.vdivider(16.0))
        .child(
            t.icon_btn("sel-ul", "Underline selection", &ic.underline, false)
                .size(28.0, 28.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    apply_pending_markup(s, MarkupKind::Underline, PEN_COLORS[2].1, tx);
                }),
        )
        .child(
            t.icon_btn("sel-so", "Strikethrough selection", &ic.strikethrough, false)
                .size(28.0, 28.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    apply_pending_markup(s, MarkupKind::StrikeOut, PEN_COLORS[2].1, tx);
                }),
        )
        .child(
            t.icon_btn("sel-dismiss", "Dismiss", &ic.x, false)
                .size(24.0, 24.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                        ann.pending_selection = None;
                    }
                    tx.clear_text_selection();
                }),
        );
    Some(crate::ui::floating(bar))
}

/// Floating action bar for editing (recolor, change markup kind, delete) a selected annotation.
pub(crate) fn selected_annot_bar(d: &Doc, t: &Theme, ic: &Icons) -> Option<El> {
    let ann = d.pdf_annots.as_ref()?;
    let (slot, target) = ann.selected_annot()?;
    let target_id = target.id;
    let current_color = target.color;
    let markup_kind = match &target.kind {
        AnnotKind::Markup { kind, .. } => Some(*kind),
        AnnotKind::Ink { .. } => None,
    };
    let palette = match &target.kind {
        AnnotKind::Ink {
            highlighter: false, ..
        } => PEN_COLORS,
        AnnotKind::Markup {
            kind: MarkupKind::Underline | MarkupKind::StrikeOut,
            ..
        } => PEN_COLORS,
        _ => HIGHLIGHT_COLORS,
    };

    let mut bar = row()
        .key("pdf-annot-edit-bar")
        .h(38.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(10.0)
        .fill(t.stage)
        .border(1.0, t.edge)
        .shadow(6.0, 22.0, color("#00000038"));

    for (i, (name, c)) in palette.iter().enumerate() {
        let c = *c;
        bar = bar.child(
            swatch_btn(
                format!("edit-c-{i}"),
                &format!("Change color to {name}"),
                c,
                c == current_color,
                t,
            )
            .on_press(move |s: &mut State| {
                let Some(doc_id) = s.doc().map(|d| d.id) else {
                    return;
                };
                let need_clean = s
                    .doc_mut()
                    .and_then(|d| d.pdf_annots.as_mut())
                    .is_some_and(|a| {
                        a.update_annotation(slot, target_id, c, None) && a.clean_base_dirty
                    });
                if need_clean {
                    ensure_clean_base(s, doc_id);
                }
            }),
        );
    }
    if let Some(mk) = markup_kind {
        bar = bar.child(t.vdivider(16.0));
        for (key, label, icon, kind) in [
            ("edit-mk-hl", "Highlight", &ic.highlighter, MarkupKind::Highlight),
            ("edit-mk-ul", "Underline", &ic.underline, MarkupKind::Underline),
            ("edit-mk-so", "Strikethrough", &ic.strikethrough, MarkupKind::StrikeOut),
        ] {
            bar = bar.child(
                t.icon_btn(key, label, icon, mk == kind)
                    .size(28.0, 28.0)
                    .on_press(move |s: &mut State| {
                        let Some(doc_id) = s.doc().map(|d| d.id) else {
                            return;
                        };
                        let need_clean = s
                            .doc_mut()
                            .and_then(|d| d.pdf_annots.as_mut())
                            .is_some_and(|a| {
                                a.update_annotation(slot, target_id, current_color, Some(kind))
                                    && a.clean_base_dirty
                            });
                        if need_clean {
                            ensure_clean_base(s, doc_id);
                        }
                    }),
            );
        }
    }
    bar = bar
        .child(t.vdivider(16.0))
        .child(
            t.icon_btn("edit-del", "Delete annotation (Delete)", &ic.trash, false)
                .size(28.0, 28.0)
                .on_press(move |s: &mut State| {
                    let Some(doc_id) = s.doc().map(|d| d.id) else {
                        return;
                    };
                    let need_clean = s
                        .doc_mut()
                        .and_then(|d| d.pdf_annots.as_mut())
                        .is_some_and(|a| {
                            a.remove_by_id(slot, target_id, false).is_some() && a.clean_base_dirty
                        });
                    if need_clean {
                        ensure_clean_base(s, doc_id);
                    }
                }),
        )
        .child(
            t.icon_btn("edit-close", "Deselect (Esc)", &ic.x, false)
                .size(24.0, 24.0)
                .on_press(|s: &mut State| {
                    if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                        ann.selected = None;
                    }
                }),
        );
    Some(crate::ui::floating(bar))
}
