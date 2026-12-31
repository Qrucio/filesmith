//! Chrome-style PDF annotation toolbar, floating quick-pickers, pointer/selection
//! handlers, overlay mounting, and FileSmith save/load orchestration.

use super::{
    AnnotColor, AnnotKind, AnnotTool, BarDrag, DockEdge, HIGHLIGHT_COLORS, HIGHLIGHT_INK_OPACITY,
    HIGHLIGHT_OPACITY, HIGHLIGHTER_WIDTHS, LiveStroke, MarkupKind, NormPoint, PEN_COLORS,
    PEN_WIDTHS, PdfAnnotState, PendingSelection, RDP_EPSILON_NORM, display_to_norm,
    merge_line_rects, pdf_io, pick_annotation, simplify_rdp,
};
use crate::{
    Doc, State,
    engine::Kind,
    icons::Icons,
    pdf_text::PdfRect,
    ui::{Theme, color, ease},
};
use rune::{
    Anim, BlendMode, Cursor, Curve, Drag, El, Key, Mods, Phase, PopupItem, PopupMenu,
    SelectionChange, SelectionMenuContext, Spring, SurfaceFit, Transition, Tx, col, el, row,
};
use std::path::PathBuf;

pub(crate) const BAR_THICKNESS: f32 = 42.0;
pub(crate) const BAR_INSET: f32 = 14.0;
pub(crate) const BAR_COLLAPSE_THRESHOLD: f32 = 12.0;
const BAR_SNAP_HYSTERESIS: f32 = 0.80;
const FLICK_PROJECTION_SECS: f32 = 0.14;
const BAR_PAD: f32 = 6.0;
const BAR_GAP: f32 = 6.0;
const GRIP_SIZE: f32 = 24.0;
const SAVE_FEEDBACK: rune::WakeKey = rune::WakeKey::new(3);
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
        let result = pdf_io::load_annotations(&path);
        handle.update(move |s: &mut State, tx: &mut Tx| {
            let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                tx.live_only();
                return;
            };
            let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
            match result {
                Ok(pages) => {
                    let had_any = !pages.is_empty();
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
    ann.clean_base_dirty = false;
    if ann.deleted_source_objs.is_empty() {
        ann.drop_clean_base();
        let stage_w = d.pdf_last_stage_w;
        invalidate_pdf_rasters(d);
        s.schedule_pdf_pages(id, stage_w);
        return;
    }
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
                invalidate_pdf_rasters(d);
                w
            };
            s.schedule_pdf_pages(id, stage_w);
        });
    });
}

fn invalidate_pdf_rasters(d: &mut Doc) {
    d.pdf_page_renders.clear();
    d.pdf_render_lru.clear();
    d.thumbs.clear();
    d.pdf_renderers = Default::default();
    #[cfg(target_os = "linux")]
    {
        d.tiles = Default::default();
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
    let (pages_snap, deleted_snap) = {
        let ann = s.docs[pos]
            .pdf_annots
            .as_ref()
            .ok_or("No annotations to save")?;
        (ann.pages.clone(), ann.deleted_source_objs.clone())
    };
    let written = pdf_io::save_pdf_with_annotations(&src, &dest, &pages_snap, &deleted_snap)?;
    let stage_w = {
        let d = &mut s.docs[pos];
        if let Some(ann) = d.pdf_annots.as_mut() {
            ann.mark_saved(&written);
        }
        if update_path {
            d.path = Some(dest);
            d.tab_width = Default::default();
            s.tab_labels.take();
        }
        invalidate_pdf_rasters(d);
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
    if change.dragging() {
        tx.live_only();
        return;
    }
    if change.cleared() {
        let had = d
            .pdf_annots
            .as_mut()
            .and_then(|a| a.pending_selection.take())
            .is_some_and(|p| p.page_slot == orig_n.saturating_sub(1) as usize);
        if !had {
            tx.live_only();
        }
        return;
    }
    let Some(sel) = change.selection() else {
        tx.live_only();
        return;
    };
    let Some((page_slot, rects, preview)) = collect_selection_rects(d, orig_n, sel) else {
        tx.live_only();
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
            }) =>
        {
            if let Some(ann) = s.doc_mut().and_then(|d| d.pdf_annots.as_mut()) {
                if ann.pending_selection.take().is_some() {
                    tx.clear_text_selection();
                } else if ann.selected.take().is_some() {
                    // deselect
                } else {
                    ann.tool = AnnotTool::Select;
                    ann.live_stroke = None;
                }
            }
            return true;
        }
        Key::Text(c) if c == "a" && !mods.cmd && !mods.ctrl => {
            toggle_toolbar(s);
            return true;
        }
        _ => {}
    }
    let toolbar_open = s
        .doc()
        .and_then(|d| d.pdf_annots.as_ref())
        .is_some_and(|a| a.toolbar_open);
    if toolbar_open {
        match key {
            Key::Text(c) if c == "v" => {
                set_tool(s, AnnotTool::Select);
                return true;
            }
            Key::Text(c) if c == "p" => {
                set_tool(s, AnnotTool::Pen);
                return true;
            }
            Key::Text(c) if c == "h" => {
                set_tool(s, AnnotTool::Highlighter);
                return true;
            }
            Key::Text(c) if c == "e" => {
                set_tool(s, AnnotTool::Eraser);
                return true;
            }
            _ => {}
        }
    }
    false
}

fn set_tool(s: &mut State, tool: AnnotTool) {
    if let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Pdf) {
        let ann = d.pdf_annots.get_or_insert_with(PdfAnnotState::new);
        ann.tool = tool;
        ann.live_stroke = None;
        if tool != AnnotTool::Select {
            ann.pending_selection = None;
            ann.selected = None;
        }
    }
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
    let cursor = match tool {
        AnnotTool::Pen | AnnotTool::Highlighter => Cursor::Crosshair,
        AnnotTool::Eraser => Cursor::Pointer,
        AnnotTool::Select => Cursor::Default,
    };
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
                        match drag.phase {
                            Phase::Down => {
                                let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                    return;
                                };
                                let size = PdfAnnotState::overlay_size(pw, ph, scale);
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
                                ann.live_stroke = Some(LiveStroke::begin(
                                    page_slot,
                                    rot,
                                    highlighter,
                                    color,
                                    opacity,
                                    width_pt,
                                    page_pt,
                                    size,
                                    norm,
                                ));
                            }
                            Phase::Move => {
                                // Fast path: mutate GPU Pixels buffer in place, zero view rebuild!
                                if let Some(live) = s
                                    .doc_mut()
                                    .filter(|d| d.id == doc_id)
                                    .and_then(|d| d.pdf_annots.as_mut())
                                    .and_then(|a| a.live_stroke.as_mut())
                                {
                                    let _ = live.push_point(norm);
                                }
                                tx.live_only();
                            }
                            Phase::Up => {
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
                    AnnotTool::Eraser => match drag.phase {
                        Phase::Down | Phase::Move => {
                            let (hit, need_clean) = {
                                let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) else {
                                    tx.live_only();
                                    return;
                                };
                                let Some(ann) = d.pdf_annots.as_mut() else {
                                    tx.live_only();
                                    return;
                                };
                                if let Some(hit_idx) = pick_annotation(
                                    ann.page_annots(page_slot),
                                    norm,
                                    ERASER_TOL_PT,
                                    page_pt,
                                ) {
                                    let hit_id = ann.page_annots(page_slot)[hit_idx].id;
                                    ann.remove_by_id(page_slot, hit_id, true);
                                    (true, ann.clean_base_dirty)
                                } else {
                                    (false, false)
                                }
                            };
                            if need_clean {
                                ensure_clean_base(s, doc_id);
                            }
                            if !hit {
                                tx.live_only();
                            }
                        }
                        Phase::Up => {
                            if let Some(ann) = s
                                .doc_mut()
                                .filter(|d| d.id == doc_id)
                                .and_then(|d| d.pdf_annots.as_mut())
                            {
                                ann.commit_erase_batch();
                            }
                        }
                    },
                    AnnotTool::Select => {}
                }
            }),
    );
    sheet
}

/// Overlay `El` builder that renders committed annotation bitmaps (at most 2 `El`s per page:
/// Multiply highlights layer + Normal ink/markup layer) plus the active live stroke bitmap.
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
    let (mul_px, norm_px) = {
        let mut cache = d.pdf_annot_overlays.borrow_mut();
        cache.ensure(ann, page_slot, rot, pw, ph, d.pdf_scale, upright_page_pt(d, orig_n))
    };
    if let Some(px) = mul_px {
        sheet = sheet.child(
            el().key(format!("pdf-ann-mul-{orig_n}"))
                .size(pw, ph)
                .pixels_fit(&px, SurfaceFit::Fit)
                .blend_mode(BlendMode::Multiply)
                .absolute(0.0, 0.0)
                .inert(),
        );
    }
    if let Some(px) = norm_px {
        sheet = sheet.child(
            el().key(format!("pdf-ann-norm-{orig_n}"))
                .size(pw, ph)
                .pixels_fit(&px, SurfaceFit::Fit)
                .absolute(0.0, 0.0)
                .inert(),
        );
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
            live_el = live_el.blend_mode(BlendMode::Multiply);
        }
        sheet = sheet.child(live_el);
    }
    sheet
}

/// Separate interior-mutable LRU cache owned by `Doc` so `view(&State, ...)` can lazily build
/// only the overlay bitmaps for currently mounted pages without mutating `State`.
#[derive(Default)]
pub struct OverlayCache {
    entries: std::collections::BTreeMap<usize, super::CachedOverlay>,
    lru: std::collections::VecDeque<usize>,
}

impl OverlayCache {
    pub fn ensure(
        &mut self,
        ann: &PdfAnnotState,
        page_slot: usize,
        ui_rot: u8,
        pw: f32,
        ph: f32,
        scale: f32,
        upright_page_pt: (f32, f32),
    ) -> (Option<rune::Pixels>, Option<rune::Pixels>) {
        if !ann.has_overlay_annots(page_slot) {
            self.entries.remove(&page_slot);
            self.lru.retain(|&s| s != page_slot);
            return (None, None);
        }
        let target = PdfAnnotState::overlay_size(pw, ph, scale);
        let rev = ann.page_revision(page_slot);
        let selected_id = ann
            .selected
            .filter(|&(slot, _)| slot == page_slot)
            .map(|(_, id)| id);
        let rot = ui_rot % 4;
        let fresh = self.entries.get(&page_slot).is_some_and(|c| {
            let size_ok = c.size.0.abs_diff(target.0) * 10 <= target.0.max(1)
                && c.size.1.abs_diff(target.1) * 10 <= target.1.max(1);
            c.rev == rev && c.ui_rot == rot && c.selected_id == selected_id && size_ok
        });
        if fresh {
            self.lru.retain(|&s| s != page_slot);
            self.lru.push_back(page_slot);
            let c = &self.entries[&page_slot];
            return (c.multiply_px.clone(), c.normal_px.clone());
        }
        let annots = ann.page_annots(page_slot);
        let (mul_buf, norm_buf) =
            super::raster::raster_page_overlays(annots, target, rot, upright_page_pt, selected_id);
        let multiply_px = mul_buf.map(|buf| rune::Pixels::from_rgba(target.0, target.1, buf));
        let normal_px = norm_buf.map(|buf| rune::Pixels::from_rgba(target.0, target.1, buf));
        let entry = super::CachedOverlay {
            multiply_px: multiply_px.clone(),
            normal_px: normal_px.clone(),
            size: target,
            rev,
            ui_rot: rot,
            selected_id,
        };
        self.entries.insert(page_slot, entry);
        self.lru.retain(|&s| s != page_slot);
        self.lru.push_back(page_slot);
        while self.entries.len() > super::MAX_OVERLAY_CACHE_PAGES {
            if let Some(evict) = self.lru.pop_front() {
                self.entries.remove(&evict);
            } else {
                break;
            }
        }
        (multiply_px, normal_px)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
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
    // padding(2) + grip + div + 4 tools(30*4 + 2*3) + div + undo/redo(30*2 + 2) + div + save(28) + close(26)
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
    parts.push(28.0 + 2.0 + 26.0);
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

fn handle_bar_drag(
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
                collapsed: false,
                velocity: [0.0, 0.0],
                last_time: now,
                snap_target: ann.bar_dock,
            });
            tx.set_cursor(Some(Cursor::Grabbing));
        }
        Phase::Move => {
            let mut should_animate = false;
            if let Some(bd) = ann.bar_drag.as_mut() {
                if !bd.collapsed && drag.dx.hypot(drag.dy) >= BAR_COLLAPSE_THRESHOLD {
                    bd.collapsed = true;
                    should_animate = true;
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
                }
                bd.last_time = now;
                bd.current_anchor = anchor;
                let next_snap = nearest_dock_edge(anchor, stage_w, stage_h, bd.snap_target);
                if next_snap != bd.snap_target {
                    bd.snap_target = next_snap;
                    should_animate = true;
                }
            }
            if should_animate {
                tx.animated();
            }
        }
        Phase::Up => {
            tx.set_cursor(None);
            if let Some(bd) = ann.bar_drag.take()
                && !drag.cancelled
                && !drag.escaped
            {
                let projected = project_flick_center(bd.current_anchor, bd.velocity);
                ann.bar_dock = nearest_dock_edge(projected, stage_w, stage_h, bd.snap_target);
            }
            tx.animated();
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
    s: &State,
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
    let bar_drag = ann.and_then(|a| a.bar_drag);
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
    let cx = origin_x + anchor[0];
    let cy = origin_y + anchor[1];

    let hl_color = ann.map(|a| a.highlight_color).unwrap_or(HIGHLIGHT_COLORS[0].1);
    let pen_color = ann.map(|a| a.pen_color).unwrap_or(PEN_COLORS[1].1);
    let pen_w = ann.map(|a| a.pen_width_pt).unwrap_or(PEN_WIDTHS[1].1);
    let hl_w = ann
        .map(|a| a.highlighter_width_pt)
        .unwrap_or(HIGHLIGHTER_WIDTHS[1].1);
    let dirty = ann.is_some_and(|a| a.dirty);
    let can_undo = ann.is_some_and(|a| !a.undo.is_empty());
    let can_redo = ann.is_some_and(|a| !a.redo.is_empty());
    let saved_flash = !dirty && s.save_confirmation.is_some_and(|(id, _)| id == d.id);
    let doc_id = d.id;

    let mut out = Vec::with_capacity(2);
    if let Some(bd) = bar_drag {
        let [zw, zh] = bar_size(bd.snap_target, tool);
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
            .transition(Transition::opacity().combined(Transition::scale(0.72)))
            .transition_motion(
                Curve::Spring(Spring::new(0.24, 0.09)),
                ease(0.10),
            )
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

        let save_tip = if saved_flash {
            "Saved"
        } else if dirty {
            "Save annotations (Ctrl+S)"
        } else {
            "Save annotated copy (Ctrl+Shift+S)"
        };
        let save_btn = if dirty {
            row()
                .key("ann-save")
                .role("button")
                .label(save_tip)
                .help(save_tip)
                .help_delay(0.35)
                .focusable(true)
                .keeps_text_selection()
                .cursor(Cursor::Pointer)
                .size(28.0, 28.0)
                .center()
                .radius(7.0)
                .fill(t.accent)
                .press_scale(0.94)
                .press_motion(ease(0.09), ease(0.16))
                .child(t.icon(&ic.save, 16.0, t.action_ink))
                .on_press(|s: &mut State, tx: &mut Tx| save_pdf(s, false, tx))
        } else {
            t.icon_btn(
                "ann-save",
                save_tip,
                if saved_flash { &ic.check } else { &ic.save },
                false,
            )
            .size(28.0, 28.0)
            .color_text_if(saved_flash, t.good)
            .on_press(|s: &mut State, tx: &mut Tx| save_pdf(s, true, tx))
        };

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
            .transition(Transition::opacity().combined(Transition::scale(0.86)))
            .transition_motion(ease(0.18), ease(0.09))
            .enter_delay(0.05)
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
            .child(orient(2.0).child(save_btn).child(close_btn))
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
        } else if is_dragging {
            1.03
        } else {
            1.0
        })
        .cursor(if is_dragging {
            Cursor::Grabbing
        } else {
            Cursor::Grab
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
                c == ann.highlight_color,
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

trait ElExt {
    fn color_text_if(self, on: bool, c: rune::Color) -> Self;
}

impl ElExt for El {
    fn color_text_if(self, on: bool, c: rune::Color) -> Self {
        if on { self.border(1.0, c) } else { self }
    }
}
