//! In-app Print dialog (`Ctrl+P` / `⌘P`) and spooling pipeline.
//!
//! Spools directly through CUPS (`lp`) on Unix without blocking the UI thread,
//! and always offers **Save PDF…** so every printable format can be exported
//! even when no physical printer is attached.
//!
//! - **PDF**: clean files go straight to `lp` (full vector fidelity). Annotated,
//!   reordered/deleted, or view-rotated PDFs are snapshotted into a temp PDF via
//!   `pdf_annot::pdf_io::save_pdf_with_annotations_and_order` without touching the
//!   source file or clearing dirty flags.
//! - **Image**: decoded (with EXIF + viewer rotation), flattened onto white, and
//!   wrapped in a clean single-page PDF sized for the chosen orientation and scale.
//!   Unrotated JPEGs with `NoTransforms` EXIF embed losslessly via `/DCTDecode`.
//! - **Text / Markdown / Code / HTML / DOCX**: typeset into a clean paginated
//!   PDF using standard Type1 fonts (Helvetica / Helvetica-Bold / Courier) with
//!   word wrapping, quiet headers/footers, and accurate page ranges.

use super::*;
use crate::pdf_annot::pdf_io;
use crate::writing::TextFormat;
use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Object, ObjectId, Stream, dictionary};
use pulldown_cmark::{Event as MdEvent, HeadingLevel, Options as MdOptions, Parser as MdParser, Tag, TagEnd};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const MAX_COPIES: u32 = 99;
const MAX_IMAGE_EDGE: u32 = 4096;
const MAX_LARGE_TEXT_BYTES: usize = 512 * 1024;
const PREVIEW_LONG_EDGE: u32 = 760;
const PRINT_KEY_LABEL: &str = if cfg!(target_os = "macos") {
    "⌘P"
} else {
    "Ctrl+P"
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Destination {
    Printer(String),
    SavePdf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewKey {
    Pdf {
        page_1based: usize,
        orientation: Orientation,
        scale: ScaleMode,
    },
    Image {
        orientation: Orientation,
        scale: ScaleMode,
    },
    Text {
        page_1based: usize,
        orientation: Orientation,
    },
}

#[derive(Clone)]
enum PreviewSource {
    Pdf {
        path: PathBuf,
        #[allow(dead_code)]
        dir: Option<Arc<tempfile::TempDir>>,
        page_count: usize,
    },
    Image {
        rgba: Arc<image::RgbaImage>,
    },
    Text {
        pdf_path: PathBuf,
        orientation: Orientation,
        page_count: usize,
    },
}

#[derive(Clone)]
struct PreviewRequest {
    doc_id: u64,
    generation: u64,
    key: PreviewKey,
    pdf_job: Option<PreparedPdfSnapshot>,
    image_job: Option<(PathBuf, u8)>,
    text_job: Option<TextJob>,
    cached_source: Option<PreviewSource>,
    preview_dir: Option<Arc<tempfile::TempDir>>,
}

#[derive(Clone)]
struct PreparedPdfSnapshot {
    src: PathBuf,
    dirty: bool,
    pages_snap: BTreeMap<usize, Vec<pdf_annot::Annotation>>,
    deleted_snap: HashSet<ObjectId>,
    order_snap: Option<Vec<(u32, u8)>>,
    rotation: u8,
    page_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageScope {
    All,
    Current,
    Range,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Orientation {
    Auto,
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Duplex {
    Off,
    LongEdge,
    ShortEdge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScaleMode {
    Fit,
    Actual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PrinterLoad {
    Loading,
    Loaded {
        printers: Vec<String>,
        default: Option<String>,
    },
    Unavailable(String),
}

#[derive(Clone, Debug)]
pub(crate) struct PrintArgs {
    pub printer: Option<String>,
    pub title: String,
    pub copies: u32,
    pub page_ranges: Option<String>,
    pub orientation: Orientation,
    pub duplex: Duplex,
    pub scale: ScaleMode,
    pub is_image: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PrintOutcome {
    Sent { printer: Option<String>, copies: u32 },
    Saved { path: PathBuf },
}

pub(crate) struct DialogState {
    doc_id: u64,
    title: String,
    kind: Kind,
    total_pages: Option<usize>,
    current_page: usize,
    dirty_pdf: bool,
    copies: TextEdit,
    page_scope: PageScope,
    range_input: TextEdit,
    orientation: Orientation,
    duplex: Duplex,
    scale: ScaleMode,
    printers: PrinterLoad,
    destination: Destination,
    dest_menu_open: bool,
    submitting: bool,
    error: Option<String>,
    text_snapshot: Option<TextJob>,
    // Live preview state
    preview_dir: Option<Arc<tempfile::TempDir>>,
    preview_source: Option<PreviewSource>,
    preview_px: Option<(Pixels, f32, f32)>,
    preview_key: Option<PreviewKey>,
    preview_gen: u64,
    preview_pos: usize,
    preview_loading: bool,
    preview_error: Option<String>,
}

#[derive(Clone, Debug)]
struct TextJob {
    title: String,
    source: TextSource,
    truncated: bool,
}

#[derive(Clone, Debug)]
enum TextSource {
    Plain(String),
    Code(String),
    Markdown(String),
}

enum PreparedJob {
    Pdf {
        src: PathBuf,
        dirty: bool,
        pages_snap: BTreeMap<usize, Vec<pdf_annot::Annotation>>,
        deleted_snap: HashSet<ObjectId>,
        order_snap: Option<Vec<(u32, u8)>>,
        rotation: u8,
        selected_pages: Option<Vec<usize>>,
    },
    Image {
        src: PathBuf,
        rotation: u8,
        orientation: Orientation,
        scale: ScaleMode,
    },
    Text {
        job: TextJob,
        orientation: Orientation,
        selected_pages: Option<Vec<usize>>,
    },
}

enum OutputTarget {
    Printer(PrintArgs),
    SavePdf(PathBuf),
}

pub(crate) fn can_print(d: &Doc) -> bool {
    !d.loading
        && d.error.is_none()
        && match d.kind() {
            Kind::Pdf => d.path.is_some() && !d.data.pages.is_empty(),
            Kind::Image => d.path.is_some() && !d.video.remote(),
            Kind::Text => d.body.is_some() || d.large_doc.is_some(),
            Kind::Audio | Kind::Video | Kind::Archive => false,
        }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(id) = s.doc().map(|d| d.id) else {
        return;
    };
    open_doc(s, id, tx);
}

pub(crate) fn open_doc(s: &mut State, doc_id: u64, tx: &mut Tx) {
    let Some(d) = s.docs.iter().find(|d| d.id == doc_id) else {
        return;
    };
    if d.loading {
        s.message = "Wait for the file to finish opening before printing.".into();
        return;
    }
    if d.error.is_some() {
        return;
    }
    if matches!(d.kind(), Kind::Audio | Kind::Video | Kind::Archive) {
        s.message = "Audio and video can’t be printed.".into();
        return;
    }
    if d.kind() == Kind::Pdf && d.data.pages.is_empty() {
        s.message = "This PDF has no pages to print.".into();
        return;
    }
    if matches!(d.kind(), Kind::Pdf | Kind::Image) && (d.path.is_none() || d.video.remote()) {
        s.message = "This file can’t be printed from its current location.".into();
        return;
    }

    s.tab_menu = None;
    s.shortcuts = false;
    s.switcher = None;
    s.stream_form = None;
    s.player.tracks_open = false;
    s.player.episodes_open = false;
    s.samples_open = false;

    let kind = d.kind();
    let title = d.source_name();
    let dirty_pdf = kind == Kind::Pdf
        && (d.pdf_annots.as_ref().is_some_and(|a| a.dirty)
            || d.pdf_pages_dirty
            || d.pdf_rotation % 4 != 0);
    let text_snapshot = (kind == Kind::Text).then(|| snapshot_text(d, &title));
    let total_pages = match kind {
        Kind::Pdf => Some(d.data.pages.len()),
        Kind::Image => Some(1),
        Kind::Text => None,
        Kind::Audio | Kind::Video | Kind::Archive => return,
    };
    let current_page = if kind == Kind::Pdf {
        (d.page + 1).clamp(1, d.data.pages.len().max(1))
    } else {
        1
    };
    let doc_id = d.id;
    let count_job = text_snapshot.clone();

    let preview_dir = tempfile::Builder::new()
        .prefix("filesmith-preview-")
        .tempdir()
        .ok()
        .map(Arc::new);
    s.print_dialog = Some(DialogState {
        doc_id,
        title,
        kind,
        total_pages,
        current_page,
        dirty_pdf,
        copies: TextEdit::new("1"),
        page_scope: PageScope::All,
        range_input: TextEdit::new(""),
        orientation: Orientation::Auto,
        duplex: Duplex::Off,
        scale: ScaleMode::Fit,
        printers: PrinterLoad::Loading,
        destination: Destination::SavePdf,
        dest_menu_open: false,
        submitting: false,
        error: None,
        text_snapshot,
        preview_dir,
        preview_source: None,
        preview_px: None,
        preview_key: None,
        preview_gen: 0,
        preview_pos: if kind == Kind::Pdf {
            current_page.saturating_sub(1)
        } else {
            0
        },
        preview_loading: true,
        preview_error: None,
    });
    tx.focus("print-submit", false);
    tx.animated();

    request_preview(s);

    if let Some(handle) = s.handle.clone() {
        let _ = rune::task::spawn_background("list printers", move || {
            let load = discover_printers();
            let text_pages = count_job.as_ref().map(|j| count_text_pages(j, Orientation::Auto));
            handle.update(move |s: &mut State, tx| {
                let Some(dlg) = s.print_dialog.as_mut().filter(|p| p.doc_id == doc_id) else {
                    return;
                };
                dlg.destination = match &load {
                    PrinterLoad::Loaded { printers, default } if !printers.is_empty() => {
                        let chosen = default
                            .clone()
                            .filter(|name| printers.contains(name))
                            .or_else(|| printers.first().cloned());
                        chosen.map_or(Destination::SavePdf, Destination::Printer)
                    }
                    _ => Destination::SavePdf,
                };
                dlg.printers = load;
                if dlg.total_pages.is_none()
                    && let Some(n) = text_pages
                {
                    dlg.total_pages = Some(n);
                }
                tx.animated();
            });
        });
    }
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    s.print_dialog = None;
    s.focus_document(tx);
    tx.animated();
}

pub(crate) fn key(s: &mut State, key: &Key, _mods: rune::Mods, tx: &mut Tx) -> bool {
    match key {
        Key::Escape => {
            if s.print_dialog.as_ref().is_some_and(|d| d.dest_menu_open) {
                if let Some(d) = s.print_dialog.as_mut() {
                    d.dest_menu_open = false;
                }
                tx.animated();
            } else {
                close(s, tx);
            }
        }
        Key::Enter => {
            if s.print_dialog.as_ref().is_some_and(|d| d.dest_menu_open) {
                if let Some(d) = s.print_dialog.as_mut() {
                    d.dest_menu_open = false;
                }
                tx.animated();
            } else if can_primary_now(s) {
                run_primary(s, tx);
            }
        }
        Key::Left | Key::Right => {
            let pages = s.print_dialog.as_ref().map(effective_pages).unwrap_or_default();
            if pages.len() > 1 {
                let delta: isize = if matches!(key, Key::Left) { -1 } else { 1 };
                step_preview(s, delta);
            } else {
                return false;
            }
        }
        Key::Command('p') => {}
        Key::Command('q') => tx.request_quit(),
        _ => return false,
    }
    true
}

fn effective_pages(dlg: &DialogState) -> Vec<usize> {
    match dlg.kind {
        Kind::Image => vec![1],
        Kind::Pdf | Kind::Text => match dlg.page_scope {
            PageScope::All => {
                let n = dlg.total_pages.unwrap_or(1).max(1);
                (1..=n).collect()
            }
            PageScope::Current => vec![dlg.current_page.max(1)],
            PageScope::Range => match dlg.total_pages {
                Some(total) => parse_page_range(&dlg.range_input.text, total)
                    .unwrap_or_else(|_| vec![1]),
                None => parse_page_range_unbounded(&dlg.range_input.text)
                    .unwrap_or_else(|_| vec![1]),
            },
        },
        _ => vec![1],
    }
}

fn current_preview_key(dlg: &DialogState) -> PreviewKey {
    let pages = effective_pages(dlg);
    let pos = dlg.preview_pos.min(pages.len().saturating_sub(1));
    let page_1based = pages.get(pos).copied().unwrap_or(1);
    match dlg.kind {
        Kind::Pdf => PreviewKey::Pdf {
            page_1based,
            orientation: dlg.orientation,
            scale: dlg.scale,
        },
        Kind::Image => PreviewKey::Image {
            orientation: dlg.orientation,
            scale: dlg.scale,
        },
        _ => PreviewKey::Text {
            page_1based,
            orientation: dlg.orientation,
        },
    }
}

fn step_preview(s: &mut State, delta: isize) {
    let changed = if let Some(dlg) = s.print_dialog.as_mut() {
        let len = effective_pages(dlg).len();
        if len <= 1 {
            return;
        }
        let next = (dlg.preview_pos as isize + delta).clamp(0, len as isize - 1) as usize;
        if next != dlg.preview_pos {
            dlg.preview_pos = next;
            true
        } else {
            false
        }
    } else {
        false
    };
    if changed {
        request_preview(s);
    }
}

fn request_preview(s: &mut State) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let req = {
        let Some(dlg) = s.print_dialog.as_mut() else {
            return;
        };
        let pages = effective_pages(dlg);
        dlg.preview_pos = dlg.preview_pos.min(pages.len().saturating_sub(1));
        let key = current_preview_key(dlg);
        if dlg.preview_key == Some(key) && (dlg.preview_px.is_some() || dlg.preview_loading) {
            return;
        }
        dlg.preview_gen = dlg.preview_gen.wrapping_add(1);
        dlg.preview_key = Some(key);
        dlg.preview_loading = true;
        dlg.preview_error = None;
        let generation = dlg.preview_gen;
        let doc_id = dlg.doc_id;
        let cached_source = dlg.preview_source.clone();
        let preview_dir = dlg.preview_dir.clone();
        let d = s.docs.iter().find(|d| d.id == doc_id);
        let (pdf_job, image_job, text_job) = match dlg.kind {
            Kind::Pdf if cached_source.is_none() => {
                let snap = d.and_then(|d| {
                    let src = d.path.clone()?;
                    let order_snap = d.pdf_pages_dirty.then(|| d.data.pages.clone());
                    let (pages_snap, deleted_snap, ann_dirty) =
                        if let Some(ann) = d.pdf_annots.as_ref() {
                            (
                                ann.pages.clone(),
                                ann.deleted_source_objs.clone(),
                                ann.dirty,
                            )
                        } else {
                            (BTreeMap::new(), HashSet::new(), false)
                        };
                    let rotation = d.pdf_rotation % 4;
                    Some(PreparedPdfSnapshot {
                        src,
                        dirty: ann_dirty || d.pdf_pages_dirty || rotation != 0,
                        pages_snap,
                        deleted_snap,
                        order_snap,
                        rotation,
                        page_count: d.data.pages.len().max(1),
                    })
                });
                (snap, None, None)
            }
            Kind::Image if cached_source.is_none() => {
                let ij = d.and_then(|d| Some((d.path.clone()?, d.image_orientation())));
                (None, ij, None)
            }
            Kind::Text => (None, None, dlg.text_snapshot.clone()),
            _ => (None, None, None),
        };
        PreviewRequest {
            doc_id,
            generation,
            key,
            pdf_job,
            image_job,
            text_job,
            cached_source,
            preview_dir,
        }
    };

    let _ = rune::task::spawn_background("print preview", move || {
        let result = render_preview(req.clone());
        handle.update(move |s: &mut State, tx| {
            let Some(dlg) = s.print_dialog.as_mut() else {
                return;
            };
            if dlg.doc_id != req.doc_id || dlg.preview_gen != req.generation {
                return;
            }
            dlg.preview_loading = false;
            match result {
                Ok((img, new_source, updated_pages)) => {
                    let (px, w, h) = crate::px_from_rgba(img);
                    dlg.preview_px = Some((px, w as f32, h as f32));
                    dlg.preview_error = None;
                    if let Some(src) = new_source {
                        dlg.preview_source = Some(src);
                    }
                    if let Some(n) = updated_pages {
                        dlg.total_pages = Some(n);
                        let pages = effective_pages(dlg);
                        dlg.preview_pos = dlg.preview_pos.min(pages.len().saturating_sub(1));
                    }
                }
                Err(err) => {
                    dlg.preview_error = Some(err);
                }
            }
            tx.instant();
        });
    });
}

fn composite_on_sheet(
    content: &image::RgbaImage,
    orientation: Orientation,
    scale: ScaleMode,
    is_pdf: bool,
) -> image::RgbaImage {
    let (cw, ch) = content.dimensions();
    if cw == 0 || ch == 0 {
        return image::RgbaImage::from_pixel(580, 750, image::Rgba([255, 255, 255, 255]));
    }
    // In PDF Auto mode, display the exact page aspect ratio directly on pure white paper.
    if is_pdf && orientation == Orientation::Auto && scale == ScaleMode::Fit {
        return content.clone();
    }
    let landscape = match orientation {
        Orientation::Landscape => true,
        Orientation::Portrait => false,
        Orientation::Auto => cw > ch,
    };
    let (sheet_w, sheet_h) = if landscape {
        (PREVIEW_LONG_EDGE, (PREVIEW_LONG_EDGE as f32 * 612. / 792.).round() as u32)
    } else {
        ((PREVIEW_LONG_EDGE as f32 * 612. / 792.).round() as u32, PREVIEW_LONG_EDGE)
    };
    let mut sheet = image::RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([255, 255, 255, 255]));
    let pad = if is_pdf { 0.0 } else { 0.048 };
    let max_w = (sheet_w as f32 * (1.0 - 2.0 * pad)).max(1.0);
    let max_h = (sheet_h as f32 * (1.0 - 2.0 * pad)).max(1.0);
    let (draw_w, draw_h) = match scale {
        ScaleMode::Fit => {
            let s = (max_w / cw as f32).min(max_h / ch as f32);
            ((cw as f32 * s).round().max(1.0) as u32, (ch as f32 * s).round().max(1.0) as u32)
        }
        ScaleMode::Actual => {
            // Represent physical size relative to an 8.5×11 in sheet (~96 DPI preview feel for images,
            // ~12% zoomed crop for PDF so Actual vs Fit is unmistakably clear).
            let factor = if is_pdf {
                1.14 * (max_w / cw as f32).max(max_h / ch as f32).min(1.0)
            } else {
                let sheet_px_per_in = if landscape { sheet_w as f32 / 11.0 } else { sheet_w as f32 / 8.5 };
                (sheet_px_per_in / 96.0).clamp(0.18, 2.5)
            };
            (
                (cw as f32 * factor).round().max(1.0) as u32,
                (ch as f32 * factor).round().max(1.0) as u32,
            )
        }
    };
    let resized = if draw_w == cw && draw_h == ch {
        std::borrow::Cow::Borrowed(content)
    } else {
        std::borrow::Cow::Owned(image::imageops::resize(
            content,
            draw_w,
            draw_h,
            image::imageops::FilterType::Triangle,
        ))
    };
    let ox = (sheet_w as i32 - draw_w as i32) / 2;
    let oy = (sheet_h as i32 - draw_h as i32) / 2;
    for y in 0..draw_h {
        let dy = oy + y as i32;
        if dy < 0 || dy >= sheet_h as i32 {
            continue;
        }
        for x in 0..draw_w {
            let dx = ox + x as i32;
            if dx < 0 || dx >= sheet_w as i32 {
                continue;
            }
            let src_px = resized.get_pixel(x, y);
            let a = src_px[3] as f32 / 255.0;
            let dst = sheet.get_pixel_mut(dx as u32, dy as u32);
            dst[0] = (src_px[0] as f32 * a + 255.0 * (1.0 - a)).round() as u8;
            dst[1] = (src_px[1] as f32 * a + 255.0 * (1.0 - a)).round() as u8;
            dst[2] = (src_px[2] as f32 * a + 255.0 * (1.0 - a)).round() as u8;
            dst[3] = 255;
        }
    }
    sheet
}

fn render_preview(
    req: PreviewRequest,
) -> Result<(image::RgbaImage, Option<PreviewSource>, Option<usize>), String> {
    match req.key {
        PreviewKey::Pdf {
            page_1based,
            orientation,
            scale,
        } => {
            let (src_enum, new_src, count) = match req.cached_source {
                Some(s @ PreviewSource::Pdf { .. }) => {
                    let count = match &s {
                        PreviewSource::Pdf { page_count, .. } => *page_count,
                        _ => 1,
                    };
                    (s, None, Some(count))
                }
                _ => {
                    let snap = req
                        .pdf_job
                        .ok_or_else(|| "PDF is no longer available.".to_string())?;
                    let built = if !snap.dirty {
                        PreviewSource::Pdf {
                            path: snap.src,
                            dir: req.preview_dir,
                            page_count: snap.page_count,
                        }
                    } else {
                        let dir = req.preview_dir.unwrap_or_else(|| {
                            Arc::new(tempfile::Builder::new().prefix("filesmith-pv-").tempdir().unwrap())
                        });
                        let tmp_path = dir.path().join("pdf-preview.pdf");
                        if !snap.pages_snap.is_empty()
                            || !snap.deleted_snap.is_empty()
                            || snap.order_snap.is_some()
                        {
                            pdf_io::save_pdf_with_annotations_and_order(
                                &snap.src,
                                &tmp_path,
                                &snap.pages_snap,
                                &snap.deleted_snap,
                                snap.order_snap.as_deref(),
                            )
                            .map_err(|e| format!("Couldn’t preview PDF: {e}"))?;
                        } else {
                            std::fs::copy(&snap.src, &tmp_path)
                                .map_err(|e| format!("Couldn’t preview PDF: {e}"))?;
                        }
                        if snap.rotation % 4 != 0 {
                            let mut doc = crate::pdf::open(&tmp_path)
                                .map_err(|e| format!("Couldn’t open preview PDF: {e}"))?;
                            rotate_pdf_pages(&mut doc, snap.rotation)
                                .map_err(|e| format!("Couldn’t rotate preview: {e}"))?;
                            save_lopdf_to(&mut doc, &tmp_path)?;
                        }
                        PreviewSource::Pdf {
                            path: tmp_path,
                            dir: Some(dir),
                            page_count: snap.page_count,
                        }
                    };
                    let count = match &built {
                        PreviewSource::Pdf { page_count, .. } => *page_count,
                        _ => 1,
                    };
                    (built.clone(), Some(built), Some(count))
                }
            };
            let PreviewSource::Pdf { path, page_count, .. } = src_enum else {
                unreachable!()
            };
            let page = page_1based.clamp(1, page_count.max(1)) as u32;
            let raw = crate::pdf::render_width(&path, (page, 0), PREVIEW_LONG_EDGE)
                .map_err(|e| format!("Couldn’t render page {page}: {e}"))?
                .to_rgba8();
            let composed = composite_on_sheet(&raw, orientation, scale, true);
            Ok((composed, new_src, count))
        }
        PreviewKey::Image { orientation, scale } => {
            let (rgba, new_src) = match req.cached_source {
                Some(PreviewSource::Image { rgba }) => (rgba, None),
                _ => {
                    let (path, rotation) = req
                        .image_job
                        .ok_or_else(|| "Image is no longer available.".to_string())?;
                    let mut im = crate::images::decode_source(&path)
                        .map_err(|e| format!("Couldn’t preview image: {e}"))?;
                    if rotation % 4 != 0 {
                        im = crate::images::rotate(im, rotation);
                    }
                    let mut rgba = im.to_rgba8();
                    let (iw, ih) = rgba.dimensions();
                    let max_side = iw.max(ih);
                    if max_side > 1400 {
                        let s = 1400.0 / max_side as f32;
                        rgba = image::imageops::resize(
                            &rgba,
                            (iw as f32 * s).round().max(1.0) as u32,
                            (ih as f32 * s).round().max(1.0) as u32,
                            image::imageops::FilterType::Triangle,
                        );
                    }
                    let arc = Arc::new(rgba);
                    (arc.clone(), Some(PreviewSource::Image { rgba: arc }))
                }
            };
            let composed = composite_on_sheet(&rgba, orientation, scale, false);
            Ok((composed, new_src, Some(1)))
        }
        PreviewKey::Text {
            page_1based,
            orientation,
        } => {
            let (pdf_path, page_count, new_src) = match req.cached_source {
                Some(PreviewSource::Text {
                    pdf_path,
                    orientation: cached_o,
                    page_count,
                }) if cached_o == orientation && pdf_path.exists() => (pdf_path, page_count, None),
                _ => {
                    let job = req
                        .text_job
                        .ok_or_else(|| "Document is no longer available.".to_string())?;
                    let dir = req.preview_dir.ok_or_else(|| "No temp directory.".to_string())?;
                    let bytes = build_text_pdf(&job, orientation, None)?;
                    let doc = lopdf::Document::load_mem(&bytes)
                        .map_err(|e| format!("Couldn’t parse preview PDF: {e}"))?;
                    let count = doc.get_pages().len().max(1);
                    let tag = match orientation {
                        Orientation::Auto => "auto",
                        Orientation::Portrait => "port",
                        Orientation::Landscape => "land",
                    };
                    let path = dir.path().join(format!("text-{tag}.pdf"));
                    std::fs::write(&path, &bytes)
                        .map_err(|e| format!("Couldn’t write preview PDF: {e}"))?;
                    let src = PreviewSource::Text {
                        pdf_path: path.clone(),
                        orientation,
                        page_count: count,
                    };
                    (path, count, Some(src))
                }
            };
            let page = page_1based.clamp(1, page_count.max(1)) as u32;
            let raw = crate::pdf::render_width(&pdf_path, (page, 0), PREVIEW_LONG_EDGE)
                .map_err(|e| format!("Couldn’t render page {page}: {e}"))?
                .to_rgba8();
            Ok((raw, new_src, Some(page_count)))
        }
    }
}

fn can_primary_now(s: &State) -> bool {
    let Some(dlg) = s.print_dialog.as_ref() else {
        return false;
    };
    if dlg.submitting {
        return false;
    }
    match &dlg.destination {
        Destination::SavePdf => validate_pages_only(dlg).is_ok(),
        Destination::Printer(name) => {
            !name.is_empty()
                && matches!(dlg.printers, PrinterLoad::Loaded { ref printers, .. } if printers.contains(name))
                && validate_copies_and_pages(dlg).is_ok()
        }
    }
}

fn run_primary(s: &mut State, tx: &mut Tx) {
    let is_save = s
        .print_dialog
        .as_ref()
        .is_some_and(|d| matches!(d.destination, Destination::SavePdf));
    if is_save {
        save_pdf(s, tx);
    } else {
        submit(s, tx);
    }
}

fn validate_pages_only(dlg: &DialogState) -> Result<Option<Vec<usize>>, String> {
    match dlg.kind {
        Kind::Image => Ok(None),
        Kind::Pdf | Kind::Text => match dlg.page_scope {
            PageScope::All => Ok(None),
            PageScope::Current => Ok(Some(vec![dlg.current_page])),
            PageScope::Range => {
                let pages = match dlg.total_pages {
                    Some(total) => parse_page_range(&dlg.range_input.text, total)?,
                    None => parse_page_range_unbounded(&dlg.range_input.text)?,
                };
                Ok(Some(pages))
            }
        },
        _ => Ok(None),
    }
}

fn snapshot_text(d: &Doc, title: &str) -> TextJob {
    if let Some(te) = d.body.as_ref() {
        let format = d
            .text_meta
            .as_ref()
            .map_or(TextFormat::Plain, |m| m.format);
        let source = match format {
            TextFormat::Code(_) => TextSource::Code(te.text.clone()),
            TextFormat::Markdown => TextSource::Markdown(te.text.clone()),
            TextFormat::Html | TextFormat::Docx => {
                TextSource::Markdown(writing::html_to_markdown(&te.to_html()))
            }
            TextFormat::Plain => TextSource::Plain(te.text.clone()),
        };
        return TextJob {
            title: title.into(),
            source,
            truncated: false,
        };
    }
    if let Some(large) = d.large_doc.as_ref() {
        let raw = large.text.as_str();
        let truncated = raw.len() > MAX_LARGE_TEXT_BYTES;
        let slice = if truncated {
            let mut end = MAX_LARGE_TEXT_BYTES;
            while end > 0 && !raw.is_char_boundary(end) {
                end -= 1;
            }
            raw[..end].to_string()
        } else {
            raw.to_string()
        };
        let source = if large.lang.is_some() {
            TextSource::Code(slice)
        } else {
            TextSource::Plain(slice)
        };
        return TextJob {
            title: title.into(),
            source,
            truncated,
        };
    }
    TextJob {
        title: title.into(),
        source: TextSource::Plain(String::new()),
        truncated: false,
    }
}

fn snapshot_job(s: &State, dlg: &DialogState, selected_pages: Option<Vec<usize>>) -> Result<PreparedJob, String> {
    let d = s
        .docs
        .iter()
        .find(|d| d.id == dlg.doc_id)
        .ok_or_else(|| "This document is no longer open.".to_string())?;
    match dlg.kind {
        Kind::Pdf => {
            let src = d
                .path
                .clone()
                .ok_or_else(|| "This PDF has no file path.".to_string())?;
            let order_snap = d.pdf_pages_dirty.then(|| d.data.pages.clone());
            let (pages_snap, deleted_snap, ann_dirty) = if let Some(ann) = d.pdf_annots.as_ref() {
                (
                    ann.pages.clone(),
                    ann.deleted_source_objs.clone(),
                    ann.dirty,
                )
            } else {
                (BTreeMap::new(), HashSet::new(), false)
            };
            let rotation = d.pdf_rotation % 4;
            let dirty = ann_dirty || d.pdf_pages_dirty || rotation != 0;
            Ok(PreparedJob::Pdf {
                src,
                dirty,
                pages_snap,
                deleted_snap,
                order_snap,
                rotation,
                selected_pages,
            })
        }
        Kind::Image => {
            let src = d
                .path
                .clone()
                .ok_or_else(|| "This image has no file path.".to_string())?;
            Ok(PreparedJob::Image {
                src,
                rotation: d.image_orientation(),
                orientation: dlg.orientation,
                scale: dlg.scale,
            })
        }
        Kind::Text => {
            let job = dlg
                .text_snapshot
                .clone()
                .unwrap_or_else(|| snapshot_text(d, &dlg.title));
            Ok(PreparedJob::Text {
                job,
                orientation: dlg.orientation,
                selected_pages,
            })
        }
        Kind::Audio | Kind::Video | Kind::Archive => Err("This file type can’t be printed.".into()),
    }
}

fn validate_copies_and_pages(dlg: &DialogState) -> Result<(u32, Option<Vec<usize>>), String> {
    let copies = parse_copies(&dlg.copies.text)?;
    let selected_pages = match dlg.kind {
        Kind::Image => None,
        Kind::Pdf | Kind::Text => match dlg.page_scope {
            PageScope::All => None,
            PageScope::Current => Some(vec![dlg.current_page]),
            PageScope::Range => {
                let pages = match dlg.total_pages {
                    Some(total) => parse_page_range(&dlg.range_input.text, total)?,
                    None => parse_page_range_unbounded(&dlg.range_input.text)?,
                };
                Some(pages)
            }
        },
        _ => None,
    };
    Ok((copies, selected_pages))
}

fn submit(s: &mut State, tx: &mut Tx) {
    let Some(dlg) = s.print_dialog.as_ref() else {
        return;
    };
    if dlg.submitting {
        return;
    }
    let (copies, selected_pages) = match validate_copies_and_pages(dlg) {
        Ok(v) => v,
        Err(err) => {
            if let Some(dlg) = s.print_dialog.as_mut() {
                dlg.error = Some(err);
            }
            return;
        }
    };
    let printer = match &dlg.destination {
        Destination::Printer(name) => Some(name.clone()),
        Destination::SavePdf => None,
    };
    if printer.is_none() {
        if let Some(dlg) = s.print_dialog.as_mut() {
            dlg.error = Some("Choose a printer or save as PDF.".into());
        }
        return;
    }
    let job = match snapshot_job(s, dlg, selected_pages.clone()) {
        Ok(j) => j,
        Err(err) => {
            if let Some(dlg) = s.print_dialog.as_mut() {
                dlg.error = Some(err);
            }
            return;
        }
    };
    let page_ranges = selected_pages.as_deref().map(format_page_ranges);
    let args = PrintArgs {
        printer,
        title: dlg.title.clone(),
        copies,
        page_ranges,
        orientation: dlg.orientation,
        duplex: dlg.duplex,
        scale: dlg.scale,
        is_image: dlg.kind == Kind::Image,
    };
    let doc_id = dlg.doc_id;
    let Some(handle) = s.handle.clone() else {
        return;
    };
    if let Some(dlg) = s.print_dialog.as_mut() {
        dlg.submitting = true;
        dlg.error = None;
    }
    tx.animated();
    let _ = rune::task::spawn_background("print job", move || {
        let result = execute_job(job, OutputTarget::Printer(args));
        handle.update(move |s: &mut State, tx| {
            match result {
                Ok(PrintOutcome::Sent { printer, copies }) => {
                    s.print_dialog = None;
                    let target = printer.as_deref().unwrap_or("printer");
                    let label = if copies > 1 {
                        format!("Sent {copies} copies to {target}")
                    } else {
                        format!("Sent to {target}")
                    };
                    feedback::toast(s, label, tx);
                    s.focus_document(tx);
                }
                Ok(PrintOutcome::Saved { path }) => {
                    s.print_dialog = None;
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "PDF".into());
                    feedback::toast(s, format!("Saved {name}"), tx);
                    s.focus_document(tx);
                }
                Err(err) => {
                    if let Some(dlg) = s.print_dialog.as_mut().filter(|p| p.doc_id == doc_id) {
                        dlg.submitting = false;
                        dlg.error = Some(err);
                    } else {
                        s.message = format!("Couldn’t print. {err}");
                    }
                    tx.animated();
                }
            }
        });
    });
}

fn save_pdf(s: &mut State, tx: &mut Tx) {
    let Some(dlg) = s.print_dialog.as_ref() else {
        return;
    };
    if dlg.submitting {
        return;
    }
    let (_, selected_pages) = match validate_copies_and_pages(dlg) {
        Ok(v) => v,
        Err(err) => {
            if let Some(dlg) = s.print_dialog.as_mut() {
                dlg.error = Some(err);
            }
            return;
        }
    };
    let stem = Path::new(&dlg.title)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "document".into());
    let mut options = rune::FileDialogOptions::new().filter("PDF", &["pdf"]);
    options.title = "Save printable PDF".into();
    options.file_name = Some(format!("{stem}.pdf"));
    options.directory = s
        .docs
        .iter()
        .find(|d| d.id == dlg.doc_id && !d.video.remote())
        .and_then(|d| d.path.as_ref()?.parent().map(|p| p.to_owned()));
    let doc_id = dlg.doc_id;
    tx.save_file(options, move |s: &mut State, result, tx| match result {
        Ok(Some(mut dest)) => {
            if !crate::engine::extension(&dest).eq_ignore_ascii_case("pdf") {
                dest.as_mut_os_string().push(".pdf");
            }
            let Some(dlg) = s.print_dialog.as_ref().filter(|p| p.doc_id == doc_id) else {
                return;
            };
            let job = match snapshot_job(s, dlg, selected_pages.clone()) {
                Ok(j) => j,
                Err(err) => {
                    if let Some(dlg) = s.print_dialog.as_mut() {
                        dlg.error = Some(err);
                    }
                    return;
                }
            };
            let Some(handle) = s.handle.clone() else {
                return;
            };
            if let Some(dlg) = s.print_dialog.as_mut() {
                dlg.submitting = true;
                dlg.error = None;
            }
            tx.animated();
            let _ = rune::task::spawn_background("save printable pdf", move || {
                let res = execute_job(job, OutputTarget::SavePdf(dest));
                handle.update(move |s: &mut State, tx| match res {
                    Ok(PrintOutcome::Saved { path }) => {
                        s.print_dialog = None;
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "PDF".into());
                        feedback::toast(s, format!("Saved {name}"), tx);
                        s.focus_document(tx);
                    }
                    Ok(PrintOutcome::Sent { .. }) => {
                        s.print_dialog = None;
                        s.focus_document(tx);
                    }
                    Err(err) => {
                        if let Some(dlg) = s.print_dialog.as_mut().filter(|p| p.doc_id == doc_id) {
                            dlg.submitting = false;
                            dlg.error = Some(err);
                        } else {
                            s.message = format!("Couldn’t save PDF. {err}");
                        }
                        tx.animated();
                    }
                });
            });
        }
        Err(e) => {
            if let Some(dlg) = s.print_dialog.as_mut().filter(|p| p.doc_id == doc_id) {
                dlg.error = Some(e.to_string());
            }
        }
        Ok(None) => {}
    });
}

fn refresh_text_page_count(s: &mut State, orientation: Orientation) {
    if let Some(dlg) = s.print_dialog.as_mut() {
        dlg.orientation = orientation;
        if dlg.kind == Kind::Text
            && let Some(job) = dlg.text_snapshot.as_ref()
        {
            dlg.total_pages = Some(count_text_pages(job, orientation));
            let pages = effective_pages(dlg);
            dlg.preview_pos = dlg.preview_pos.min(pages.len().saturating_sub(1));
        }
        dlg.error = None;
    }
    request_preview(s);
}

// ---------------------------------------------------------------------------
// Parsing & validation helpers
// ---------------------------------------------------------------------------

pub(crate) fn parse_copies(input: &str) -> Result<u32, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter the number of copies (1–99).".into());
    }
    let n: u32 = trimmed
        .parse()
        .map_err(|_| "Copies must be a number from 1 to 99.".to_string())?;
    if !(1..=MAX_COPIES).contains(&n) {
        return Err(format!("Copies must be between 1 and {MAX_COPIES}."));
    }
    Ok(n)
}

pub(crate) fn parse_page_range(input: &str, total: usize) -> Result<Vec<usize>, String> {
    if total == 0 {
        return Err("This document has no pages.".into());
    }
    let pages = parse_page_range_unbounded(input)?;
    if let Some(&bad) = pages.iter().find(|&&p| p > total) {
        return Err(format!("Page {bad} is past the last page ({total})."));
    }
    Ok(pages)
}

fn parse_page_range_unbounded(input: &str) -> Result<Vec<usize>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter pages like 1-3, 5.".into());
    }
    let mut set = BTreeSet::new();
    for raw_part in trimmed.split(',') {
        let part = raw_part.trim();
        if part.is_empty() {
            return Err("Check the comma placement.".into());
        }
        if let Some((a_raw, b_raw)) = part.split_once('-') {
            if b_raw.contains('-') {
                return Err(format!("Check range “{part}”."));
            }
            let a_s = a_raw.trim();
            let b_s = b_raw.trim();
            if a_s.is_empty() || b_s.is_empty() {
                return Err("Use full ranges like 1-3.".into());
            }
            let a: usize = a_s
                .parse()
                .map_err(|_| "Use numbers, commas and hyphens.".to_string())?;
            let b: usize = b_s
                .parse()
                .map_err(|_| "Use numbers, commas and hyphens.".to_string())?;
            if a == 0 || b == 0 {
                return Err("Page numbers start at 1.".into());
            }
            if a > b {
                return Err(format!("Check range {a}-{b}."));
            }
            if b - a > 10_000 {
                return Err(format!("Range {a}-{b} is too large."));
            }
            for p in a..=b {
                set.insert(p);
            }
        } else {
            let p: usize = part
                .parse()
                .map_err(|_| "Use numbers, commas and hyphens.".to_string())?;
            if p == 0 {
                return Err("Page numbers start at 1.".into());
            }
            set.insert(p);
        }
    }
    if set.is_empty() {
        return Err("Enter pages like 1-3, 5.".into());
    }
    Ok(set.into_iter().collect())
}

pub(crate) fn format_page_ranges(pages: &[usize]) -> String {
    if pages.is_empty() {
        return String::new();
    }
    let mut out = Vec::new();
    let mut start = pages[0];
    let mut prev = pages[0];
    for &p in &pages[1..] {
        if p == prev + 1 {
            prev = p;
        } else {
            if start == prev {
                out.push(start.to_string());
            } else {
                out.push(format!("{start}-{prev}"));
            }
            start = p;
            prev = p;
        }
    }
    if start == prev {
        out.push(start.to_string());
    } else {
        out.push(format!("{start}-{prev}"));
    }
    out.join(",")
}

pub(crate) fn parse_lpstat_printers_e(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in stdout.lines() {
        let name = line.trim();
        if !name.is_empty()
            && !name.starts_with('-')
            && !name.chars().any(char::is_control)
            && seen.insert(name.to_string())
        {
            out.push(name.to_string());
        }
    }
    out
}

pub(crate) fn parse_lpstat_printers_a(stdout: &str) -> Vec<String> {
    let mut accepting = Vec::new();
    let mut seen = HashSet::new();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() || line.contains("not accepting") {
            continue;
        }
        if let Some(name) = line.split_whitespace().next()
            && !name.starts_with('-')
            && !name.chars().any(char::is_control)
            && seen.insert(name.to_string())
        {
            accepting.push(name.to_string());
        }
    }
    accepting
}

pub(crate) fn parse_lpstat_default(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        if let Some((_, rest)) = line.split_once(':')
            && line.to_ascii_lowercase().contains("default destination")
        {
            let name = rest.trim();
            if !name.is_empty() && !name.starts_with('-') && !name.chars().any(char::is_control) {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn sanitize_job_title(title: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "FileSmith document".into()
    } else {
        trimmed.chars().take(120).collect()
    }
}

pub(crate) fn build_lp_args(args: &PrintArgs, file: &Path) -> Vec<OsString> {
    let mut out = Vec::new();
    if let Some(printer) = args
        .printer
        .as_deref()
        .filter(|p| !p.is_empty() && !p.starts_with('-'))
    {
        out.push(OsString::from("-d"));
        out.push(OsString::from(printer));
    }
    out.push(OsString::from("-t"));
    out.push(OsString::from(sanitize_job_title(&args.title)));
    let copies = args.copies.clamp(1, MAX_COPIES);
    if copies > 1 {
        out.push(OsString::from("-n"));
        out.push(OsString::from(copies.to_string()));
    }
    if let Some(ranges) = args.page_ranges.as_deref().filter(|r| !r.is_empty()) {
        out.push(OsString::from("-o"));
        out.push(OsString::from(format!("page-ranges={ranges}")));
    }
    match args.orientation {
        Orientation::Auto => {}
        Orientation::Portrait => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("orientation-requested=3"));
        }
        Orientation::Landscape => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("orientation-requested=4"));
        }
    }
    match args.duplex {
        Duplex::Off => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("sides=one-sided"));
        }
        Duplex::LongEdge => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("sides=two-sided-long-edge"));
        }
        Duplex::ShortEdge => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("sides=two-sided-short-edge"));
        }
    }
    match args.scale {
        ScaleMode::Fit => {
            out.push(OsString::from("-o"));
            out.push(OsString::from("fit-to-page"));
        }
        ScaleMode::Actual => {
            if args.is_image {
                out.push(OsString::from("-o"));
                out.push(OsString::from("scaling=100"));
            }
        }
    }
    out.push(OsString::from("--"));
    out.push(file.as_os_str().to_os_string());
    out
}

// ---------------------------------------------------------------------------
// Printer discovery & spooling
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn discover_printers() -> PrinterLoad {
    if !command_exists("lp") {
        return PrinterLoad::Unavailable(
            "CUPS printing tools (lp) aren’t installed. You can still save a printable PDF.".into(),
        );
    }
    let printers = match Command::new("lpstat")
        .arg("-e")
        .env("LC_ALL", "C")
        .output()
    {
        Ok(out) if out.status.success() => {
            let list = parse_lpstat_printers_e(&String::from_utf8_lossy(&out.stdout));
            if !list.is_empty() {
                list
            } else {
                fallback_lpstat_a()
            }
        }
        Ok(_) => fallback_lpstat_a(),
        Err(_) => {
            return PrinterLoad::Unavailable(
                "Couldn’t query printers (lpstat not available). Save as PDF instead.".into(),
            );
        }
    };
    if printers.is_empty() {
        return PrinterLoad::Unavailable(
            "No printers found. You can still save a printable PDF.".into(),
        );
    }
    let default = Command::new("lpstat")
        .arg("-d")
        .env("LC_ALL", "C")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| parse_lpstat_default(&String::from_utf8_lossy(&o.stdout)));
    PrinterLoad::Loaded { printers, default }
}

#[cfg(unix)]
fn fallback_lpstat_a() -> Vec<String> {
    Command::new("lpstat")
        .arg("-a")
        .env("LC_ALL", "C")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_lpstat_printers_a(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

#[cfg(unix)]
fn command_exists(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file()
    })
}

#[cfg(not(unix))]
fn discover_printers() -> PrinterLoad {
    PrinterLoad::Unavailable(
        "Direct printing isn’t available on this platform yet. Save a printable PDF instead."
            .into(),
    )
}

#[cfg(unix)]
fn spool_with_lp(args: &PrintArgs, file: &Path) -> Result<PrintOutcome, String> {
    let argv = build_lp_args(args, file);
    let output = Command::new("lp")
        .args(&argv)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("Couldn’t run lp: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() {
            "The print command failed.".into()
        } else {
            detail
        });
    }
    Ok(PrintOutcome::Sent {
        printer: args.printer.clone(),
        copies: args.copies,
    })
}

#[cfg(not(unix))]
fn spool_with_lp(_args: &PrintArgs, _file: &Path) -> Result<PrintOutcome, String> {
    Err("Direct printing isn’t available on this platform yet. Save as PDF instead.".into())
}

// ---------------------------------------------------------------------------
// Job execution & PDF synthesis
// ---------------------------------------------------------------------------

fn execute_job(job: PreparedJob, target: OutputTarget) -> Result<PrintOutcome, String> {
    match job {
        PreparedJob::Pdf {
            src,
            dirty,
            pages_snap,
            deleted_snap,
            order_snap,
            rotation,
            selected_pages,
        } => {
            let need_subset_in_file =
                matches!(target, OutputTarget::SavePdf(_)) && selected_pages.is_some();
            if !dirty && !need_subset_in_file {
                return match target {
                    OutputTarget::Printer(args) => spool_with_lp(&args, &src),
                    OutputTarget::SavePdf(dest) => {
                        std::fs::copy(&src, &dest)
                            .map_err(|e| format!("Couldn’t write PDF: {e}"))?;
                        Ok(PrintOutcome::Saved { path: dest })
                    }
                };
            }
            let tmp = tempfile::Builder::new()
                .prefix("filesmith-print-")
                .suffix(".pdf")
                .tempfile()
                .map_err(|e| format!("Couldn’t create temp PDF: {e}"))?;
            let tmp_path = tmp.path().to_path_buf();
            if !pages_snap.is_empty() || !deleted_snap.is_empty() || order_snap.is_some() {
                pdf_io::save_pdf_with_annotations_and_order(
                    &src,
                    &tmp_path,
                    &pages_snap,
                    &deleted_snap,
                    order_snap.as_deref(),
                )
                .map_err(|e| format!("Couldn’t prepare PDF: {e}"))?;
            } else {
                std::fs::copy(&src, &tmp_path)
                    .map_err(|e| format!("Couldn’t copy PDF: {e}"))?;
            }
            if rotation % 4 != 0 || need_subset_in_file {
                let mut doc = crate::pdf::open(&tmp_path)
                    .map_err(|e| format!("Couldn’t open snapshot PDF: {e}"))?;
                if rotation % 4 != 0 {
                    rotate_pdf_pages(&mut doc, rotation)
                        .map_err(|e| format!("Couldn’t rotate PDF pages: {e}"))?;
                }
                if need_subset_in_file
                    && let Some(pages) = selected_pages.as_deref()
                {
                    keep_pdf_pages(&mut doc, pages)
                        .map_err(|e| format!("Couldn’t select PDF pages: {e}"))?;
                }
                save_lopdf_to(&mut doc, &tmp_path)?;
            }
            match target {
                OutputTarget::Printer(args) => spool_with_lp(&args, &tmp_path),
                OutputTarget::SavePdf(dest) => {
                    persist_temp_copy(&tmp_path, &dest)?;
                    Ok(PrintOutcome::Saved { path: dest })
                }
            }
        }
        PreparedJob::Image {
            src,
            rotation,
            orientation,
            scale,
        } => {
            let pdf_bytes = build_image_pdf(&src, rotation, orientation, scale)?;
            let mut tmp = tempfile::Builder::new()
                .prefix("filesmith-print-img-")
                .suffix(".pdf")
                .tempfile()
                .map_err(|e| format!("Couldn’t create temp PDF: {e}"))?;
            tmp.write_all(&pdf_bytes)
                .and_then(|_| tmp.flush())
                .map_err(|e| format!("Couldn’t write temp PDF: {e}"))?;
            match target {
                OutputTarget::Printer(mut args) => {
                    // Image is already baked into a properly oriented/scaled PDF page.
                    args.is_image = false;
                    args.orientation = Orientation::Auto;
                    args.page_ranges = None;
                    spool_with_lp(&args, tmp.path())
                }
                OutputTarget::SavePdf(dest) => {
                    persist_temp_copy(tmp.path(), &dest)?;
                    Ok(PrintOutcome::Saved { path: dest })
                }
            }
        }
        PreparedJob::Text {
            job,
            orientation,
            selected_pages,
        } => {
            let pdf_bytes = build_text_pdf(&job, orientation, selected_pages.as_deref())?;
            let mut tmp = tempfile::Builder::new()
                .prefix("filesmith-print-txt-")
                .suffix(".pdf")
                .tempfile()
                .map_err(|e| format!("Couldn’t create temp PDF: {e}"))?;
            tmp.write_all(&pdf_bytes)
                .and_then(|_| tmp.flush())
                .map_err(|e| format!("Couldn’t write temp PDF: {e}"))?;
            match target {
                OutputTarget::Printer(mut args) => {
                    // Selected pages are already applied in the generated PDF.
                    args.page_ranges = None;
                    args.orientation = Orientation::Auto;
                    spool_with_lp(&args, tmp.path())
                }
                OutputTarget::SavePdf(dest) => {
                    persist_temp_copy(tmp.path(), &dest)?;
                    Ok(PrintOutcome::Saved { path: dest })
                }
            }
        }
    }
}

fn persist_temp_copy(src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Couldn’t write destination PDF: {e}"))?;
    let mut input =
        std::fs::File::open(src).map_err(|e| format!("Couldn’t read temp PDF: {e}"))?;
    std::io::copy(&mut input, &mut out)
        .and_then(|_| out.flush())
        .map_err(|e| format!("Couldn’t copy PDF: {e}"))?;
    out.persist(dest)
        .map_err(|e| format!("Couldn’t save PDF: {}", e.error))?;
    Ok(())
}

fn save_lopdf_to(doc: &mut lopdf::Document, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Couldn’t save temp PDF: {e}"))?;
    doc.save_to(&mut tmp)
        .and_then(|_| tmp.flush())
        .map_err(|e| format!("Couldn’t serialize PDF: {e}"))?;
    tmp.persist(dest)
        .map_err(|e| format!("Couldn’t finalize temp PDF: {}", e.error))?;
    Ok(())
}

fn inherited_attr(doc: &lopdf::Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut cur = page_id;
    let mut depth = 0;
    while depth < 64 {
        let dict = doc.get_dictionary(cur).ok()?;
        if let Ok(val) = dict.get(key) {
            return Some(val.clone());
        }
        cur = dict.get(b"Parent").ok()?.as_reference().ok()?;
        depth += 1;
    }
    None
}

fn rotate_pdf_pages(doc: &mut lopdf::Document, cw_quarter_turns: u8) -> Result<(), String> {
    let delta = (cw_quarter_turns as i64 % 4) * 90;
    if delta == 0 {
        return Ok(());
    }
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for page_id in page_ids {
        let current = inherited_attr(doc, page_id, b"Rotate")
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        let next = (current + delta).rem_euclid(360);
        if let Ok(dict) = doc.get_dictionary_mut(page_id) {
            dict.set("Rotate", Object::Integer(next));
        }
    }
    Ok(())
}

fn keep_pdf_pages(doc: &mut lopdf::Document, pages_1based: &[usize]) -> Result<(), String> {
    if pages_1based.is_empty() {
        return Err("No pages selected.".into());
    }
    let pages = doc.get_pages();
    let total = pages.len();
    for &p in pages_1based {
        if p == 0 || p > total {
            return Err(format!("Page {p} is past the last page ({total})."));
        }
    }
    let root_id = doc
        .catalog()
        .map_err(|e| e.to_string())?
        .get(b"Pages")
        .map_err(|e| e.to_string())?
        .as_reference()
        .map_err(|e| e.to_string())?;
    let mut kids = Vec::with_capacity(pages_1based.len());
    for &p in pages_1based {
        let page_id = *pages
            .get(&(p as u32))
            .ok_or_else(|| format!("Page {p} is missing."))?;
        let mut to_copy = Vec::new();
        for key in [b"MediaBox".as_slice(), b"CropBox", b"Resources", b"Rotate"] {
            let has_local = doc
                .get_dictionary(page_id)
                .ok()
                .is_some_and(|d| d.has(key));
            if !has_local
                && let Some(val) = inherited_attr(doc, page_id, key)
            {
                to_copy.push((key, val));
            }
        }
        if let Ok(pd) = doc.get_dictionary_mut(page_id) {
            for (k, v) in to_copy {
                pd.set(k, v);
            }
            pd.set("Parent", Object::Reference(root_id));
        }
        kids.push(Object::Reference(page_id));
    }
    let count = kids.len() as i64;
    if let Ok(root) = doc.get_dictionary_mut(root_id) {
        root.set("Kids", Object::Array(kids));
        root.set("Count", Object::Integer(count));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Image -> PDF synthesis
// ---------------------------------------------------------------------------

fn image_page_geometry(
    img_w: u32,
    img_h: u32,
    orientation: Orientation,
    scale: ScaleMode,
) -> (f32, f32, f32, f32, f32, f32) {
    let w = img_w.max(1) as f32;
    let h = img_h.max(1) as f32;
    let landscape = match orientation {
        Orientation::Portrait => false,
        Orientation::Landscape => true,
        Orientation::Auto => w > h,
    };
    let (page_w, page_h) = if landscape {
        (792.0_f32, 612.0_f32)
    } else {
        (612.0_f32, 792.0_f32)
    };
    let margin = 24.0_f32;
    let avail_w = page_w - margin * 2.0;
    let avail_h = page_h - margin * 2.0;
    let (draw_w, draw_h) = match scale {
        ScaleMode::Fit => {
            let s = (avail_w / w).min(avail_h / h);
            (w * s, h * s)
        }
        ScaleMode::Actual => {
            // Map CSS 96 DPI pixels to 72 pt/in PDF points.
            (w * 72.0 / 96.0, h * 72.0 / 96.0)
        }
    };
    let x = (page_w - draw_w) * 0.5;
    let y = (page_h - draw_h) * 0.5;
    (page_w, page_h, x, y, draw_w, draw_h)
}

fn try_raw_jpeg(src: &Path, rotation: u8) -> Option<(Vec<u8>, u32, u32, &'static str)> {
    if rotation % 4 != 0 {
        return None;
    }
    let ext = crate::engine::extension(src);
    if !matches!(ext.as_str(), "jpg" | "jpeg") {
        return None;
    }
    use image::ImageDecoder;
    use image::metadata::Orientation as ExifOrientation;
    let reader = image::ImageReader::open(src).ok()?.with_guessed_format().ok()?;
    if reader.format() != Some(image::ImageFormat::Jpeg) {
        return None;
    }
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.orientation().ok()? != ExifOrientation::NoTransforms {
        return None;
    }
    let (w, h) = decoder.dimensions();
    let cs = match decoder.color_type() {
        image::ColorType::L8 => "DeviceGray",
        image::ColorType::Rgb8 => "DeviceRGB",
        _ => return None,
    };
    let bytes = std::fs::read(src).ok()?;
    Some((bytes, w, h, cs))
}

pub(crate) fn build_image_pdf(
    src: &Path,
    rotation: u8,
    orientation: Orientation,
    scale: ScaleMode,
) -> Result<Vec<u8>, String> {
    let (img_w, img_h, stream) = if let Some((jpeg, w, h, cs)) = try_raw_jpeg(src, rotation) {
        (
            w,
            h,
            Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => w as i64,
                    "Height" => h as i64,
                    "ColorSpace" => cs,
                    "BitsPerComponent" => 8,
                    "Filter" => "DCTDecode",
                },
                jpeg,
            ),
        )
    } else {
        let im = crate::images::decode_source(src)
            .map_err(|e| format!("Couldn’t read image: {e}"))?;
        let mut im = crate::images::rotate(im, rotation);
        if im.width() > MAX_IMAGE_EDGE || im.height() > MAX_IMAGE_EDGE {
            im = im.resize(
                MAX_IMAGE_EDGE,
                MAX_IMAGE_EDGE,
                image::imageops::FilterType::Lanczos3,
            );
        }
        let rgba = im.into_rgba8();
        let (w, h) = rgba.dimensions();
        let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
        for px in rgba.pixels() {
            let a = px[3] as u32;
            let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
            rgb.push(blend(px[0]));
            rgb.push(blend(px[1]));
            rgb.push(blend(px[2]));
        }
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&rgb)
            .map_err(|e| format!("Couldn’t compress image: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("Couldn’t compress image: {e}"))?;
        (
            w,
            h,
            Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => w as i64,
                    "Height" => h as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                    "Filter" => "FlateDecode",
                },
                compressed,
            ),
        )
    };

    let (page_w, page_h, x, y, draw_w, draw_h) =
        image_page_geometry(img_w, img_h, orientation, scale);
    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let img_id = doc.add_object(stream);
    let content = format!("q\n{draw_w:.2} 0 0 {draw_h:.2} {x:.2} {y:.2} cm\n/Im0 Do\nQ\n");
    let content_id = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page_id = doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
        "Resources" => dictionary! {
            "XObject" => dictionary! { "Im0" => img_id },
        },
        "Contents" => content_id,
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => vec![page_id.into()],
            "Count" => 1,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Couldn’t save image PDF: {e}"))?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Text / Markdown / Code / HTML / DOCX -> paginated PDF synthesis
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PdfFont {
    Regular,
    Bold,
    Mono,
}

impl PdfFont {
    fn resource(self) -> &'static str {
        match self {
            Self::Regular => "/F1",
            Self::Bold => "/F2",
            Self::Mono => "/F3",
        }
    }
}

#[derive(Clone, Debug)]
struct PdfLine {
    text: String,
    font: PdfFont,
    size: f32,
    leading: f32,
    indent: f32,
    space_before: f32,
    quote_bar: bool,
    rule: bool,
    gray: f32,
}

impl PdfLine {
    fn blank(height: f32) -> Self {
        Self {
            text: String::new(),
            font: PdfFont::Regular,
            size: 10.0,
            leading: height,
            indent: 0.0,
            space_before: 0.0,
            quote_bar: false,
            rule: false,
            gray: 0.08,
        }
    }
}

/// Convert UTF-8 text into a clean ASCII/WinAnsi byte-safe string for Type1 PDF fonts.
pub(crate) fn pdf_escape_winansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\t' => out.push_str("    "),
            '\r' | '\n' => {}
            '’' | '‘' => out.push('\''),
            '“' | '”' => out.push('"'),
            '–' | '—' | '−' => out.push('-'),
            '…' => out.push_str("..."),
            '•' | '·' => out.push('*'),
            '\u{00a0}' => out.push(' '),
            ' '..='~' => out.push(ch),
            c if (0xa1..=0xff).contains(&(c as u32)) => {
                // Keep Latin-1 characters verbatim via PDFDocEncoding octal escape.
                out.push_str(&format!("\\{:03o}", c as u32));
            }
            _ => out.push('?'),
        }
    }
    out
}

/// Conservative character width estimate (in em units) for standard Type1 Helvetica/Courier.
fn char_width_em(ch: char, font: PdfFont) -> f32 {
    if font == PdfFont::Mono {
        return 0.60;
    }
    let bold_scale = if font == PdfFont::Bold { 1.05 } else { 1.0 };
    let base = match ch {
        'i' | 'l' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '`' => 0.28,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' => 0.34,
        'I' => 0.30,
        ' ' => 0.29,
        'm' | 'w' | 'M' | 'W' => 0.82,
        'A'..='Z' => 0.66,
        '0'..='9' => 0.56,
        '@' | '%' => 0.88,
        _ => 0.54,
    };
    base * bold_scale
}

fn measure_width(text: &str, font: PdfFont, size: f32) -> f32 {
    text.chars().map(|c| char_width_em(c, font)).sum::<f32>() * size
}

fn wrap_paragraph(text: &str, font: PdfFont, size: f32, max_w: f32) -> Vec<String> {
    if max_w <= size {
        return vec![text.to_string()];
    }
    let normalized = text.replace('\t', "    ");
    if normalized.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut cur_w = 0.0_f32;
    let space_w = char_width_em(' ', font) * size;

    for word in normalized.split_whitespace() {
        let word_w = measure_width(word, font, size);
        if current.is_empty() {
            if word_w <= max_w {
                current.push_str(word);
                cur_w = word_w;
            } else {
                // Hard-break overly long unbroken tokens (URLs, hashes, long identifiers).
                for ch in word.chars() {
                    let cw = char_width_em(ch, font) * size;
                    if !current.is_empty() && cur_w + cw > max_w {
                        lines.push(std::mem::take(&mut current));
                        cur_w = 0.0;
                    }
                    current.push(ch);
                    cur_w += cw;
                }
            }
        } else if cur_w + space_w + word_w <= max_w {
            current.push(' ');
            current.push_str(word);
            cur_w += space_w + word_w;
        } else {
            lines.push(std::mem::take(&mut current));
            if word_w <= max_w {
                current.push_str(word);
                cur_w = word_w;
            } else {
                cur_w = 0.0;
                for ch in word.chars() {
                    let cw = char_width_em(ch, font) * size;
                    if !current.is_empty() && cur_w + cw > max_w {
                        lines.push(std::mem::take(&mut current));
                        cur_w = 0.0;
                    }
                    current.push(ch);
                    cur_w += cw;
                }
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn wrap_preserved(line: &str, font: PdfFont, size: f32, max_w: f32) -> Vec<String> {
    let expanded = line.replace('\t', "    ");
    if expanded.is_empty() {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0.0_f32;
    for ch in expanded.chars() {
        let cw = char_width_em(ch, font) * size;
        if !cur.is_empty() && cur_w + cw > max_w {
            out.push(std::mem::take(&mut cur));
            cur_w = 0.0;
        }
        cur.push(ch);
        cur_w += cw;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn layout_text_lines(job: &TextJob, content_w: f32) -> Vec<PdfLine> {
    let mut lines = Vec::new();
    match &job.source {
        TextSource::Code(text) => {
            let size = 8.5;
            let leading = 12.0;
            for raw in text.lines() {
                for part in wrap_preserved(raw, PdfFont::Mono, size, content_w) {
                    lines.push(PdfLine {
                        text: part,
                        font: PdfFont::Mono,
                        size,
                        leading,
                        indent: 0.0,
                        space_before: 0.0,
                        quote_bar: false,
                        rule: false,
                        gray: 0.08,
                    });
                }
            }
            if lines.is_empty() {
                lines.push(PdfLine::blank(leading));
            }
        }
        TextSource::Plain(text) => {
            let size = 10.5;
            let leading = 15.0;
            for raw in text.lines() {
                if raw.trim().is_empty() {
                    lines.push(PdfLine::blank(leading * 0.65));
                } else {
                    for part in wrap_paragraph(raw, PdfFont::Regular, size, content_w) {
                        lines.push(PdfLine {
                            text: part,
                            font: PdfFont::Regular,
                            size,
                            leading,
                            indent: 0.0,
                            space_before: 0.0,
                            quote_bar: false,
                            rule: false,
                            gray: 0.08,
                        });
                    }
                }
            }
            if lines.is_empty() {
                lines.push(PdfLine::blank(leading));
            }
        }
        TextSource::Markdown(md) => {
            layout_markdown_lines(md, content_w, &mut lines);
            if lines.is_empty() {
                lines.push(PdfLine::blank(15.0));
            }
        }
    }
    if job.truncated {
        lines.push(PdfLine::blank(10.0));
        lines.push(PdfLine {
            text: "[Output truncated at 512 KB for printing.]".into(),
            font: PdfFont::Mono,
            size: 8.5,
            leading: 12.0,
            indent: 0.0,
            space_before: 6.0,
            quote_bar: false,
            rule: false,
            gray: 0.45,
        });
    }
    lines
}

fn layout_markdown_lines(md: &str, content_w: f32, out: &mut Vec<PdfLine>) {
    let opts = MdOptions::ENABLE_STRIKETHROUGH | MdOptions::ENABLE_TABLES | MdOptions::ENABLE_TASKLISTS;
    let parser = MdParser::new_ext(md, opts);

    let mut heading: Option<HeadingLevel> = None;
    let mut in_code = false;
    let mut quote_depth: usize = 0;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut pending_prefix: Option<String> = None;
    let mut buf = String::new();
    let mut table_row: Vec<String> = Vec::new();
    let mut in_table_cell = false;

    let flush_buf = |out: &mut Vec<PdfLine>,
                     buf: &mut String,
                     heading: Option<HeadingLevel>,
                     in_code: bool,
                     quote_depth: usize,
                     list_depth: usize,
                     pending_prefix: &mut Option<String>,
                     content_w: f32| {
        if buf.is_empty() && !in_code {
            return;
        }
        let text = std::mem::take(buf);
        let indent = (quote_depth as f32) * 16.0 + (list_depth as f32) * 14.0;
        let avail = (content_w - indent).max(72.0);
        if in_code {
            for raw in text.split('\n') {
                for part in wrap_preserved(raw, PdfFont::Mono, 8.5, avail - 8.0) {
                    out.push(PdfLine {
                        text: part,
                        font: PdfFont::Mono,
                        size: 8.5,
                        leading: 12.0,
                        indent: indent + 8.0,
                        space_before: 0.0,
                        quote_bar: quote_depth > 0,
                        rule: false,
                        gray: 0.12,
                    });
                }
            }
            out.push(PdfLine::blank(6.0));
            return;
        }
        let (font, size, leading, space_before) = match heading {
            Some(HeadingLevel::H1) => (PdfFont::Bold, 18.0, 23.0, 10.0),
            Some(HeadingLevel::H2) => (PdfFont::Bold, 14.5, 19.0, 10.0),
            Some(HeadingLevel::H3) => (PdfFont::Bold, 12.0, 16.5, 8.0),
            Some(_) => (PdfFont::Bold, 10.5, 14.5, 6.0),
            None => (PdfFont::Regular, 10.5, 15.0, 0.0),
        };
        let prefixed = if let Some(prefix) = pending_prefix.take() {
            format!("{prefix}{text}")
        } else {
            text
        };
        let wrapped = wrap_paragraph(&prefixed, font, size, avail);
        for (i, part) in wrapped.into_iter().enumerate() {
            out.push(PdfLine {
                text: part,
                font,
                size,
                leading,
                indent,
                space_before: if i == 0 { space_before } else { 0.0 },
                quote_bar: quote_depth > 0,
                rule: false,
                gray: if quote_depth > 0 { 0.28 } else { 0.08 },
            });
        }
        if heading.is_some() {
            out.push(PdfLine::blank(4.0));
        } else if list_depth == 0 {
            out.push(PdfLine::blank(6.0));
        }
    };

    for ev in parser {
        match ev {
            MdEvent::Start(Tag::Heading { level, .. }) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                heading = Some(level);
            }
            MdEvent::End(TagEnd::Heading(_)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                heading = None;
            }
            MdEvent::Start(Tag::Paragraph) => {}
            MdEvent::End(TagEnd::Paragraph) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
            }
            MdEvent::Start(Tag::CodeBlock(_)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                in_code = true;
            }
            MdEvent::End(TagEnd::CodeBlock) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                in_code = false;
            }
            MdEvent::Start(Tag::BlockQuote(_)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                quote_depth += 1;
            }
            MdEvent::End(TagEnd::BlockQuote(_)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                quote_depth = quote_depth.saturating_sub(1);
            }
            MdEvent::Start(Tag::List(start)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                list_stack.push(start);
            }
            MdEvent::End(TagEnd::List(_)) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                list_stack.pop();
                if list_stack.is_empty() {
                    out.push(PdfLine::blank(4.0));
                }
            }
            MdEvent::Start(Tag::Item) => {
                let prefix = match list_stack.last_mut() {
                    Some(Some(n)) => {
                        let p = format!("{n}. ");
                        *n += 1;
                        p
                    }
                    _ => "* ".into(),
                };
                pending_prefix = Some(prefix);
            }
            MdEvent::End(TagEnd::Item) => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
            }
            MdEvent::Start(Tag::TableCell) => {
                in_table_cell = true;
                buf.clear();
            }
            MdEvent::End(TagEnd::TableCell) => {
                table_row.push(std::mem::take(&mut buf).trim().to_string());
                in_table_cell = false;
            }
            MdEvent::End(TagEnd::TableRow) | MdEvent::End(TagEnd::TableHead) => {
                if !table_row.is_empty() {
                    let line = table_row.join("   |   ");
                    table_row.clear();
                    for part in wrap_preserved(&line, PdfFont::Regular, 9.5, content_w) {
                        out.push(PdfLine {
                            text: part,
                            font: PdfFont::Regular,
                            size: 9.5,
                            leading: 13.5,
                            indent: 0.0,
                            space_before: 0.0,
                            quote_bar: false,
                            rule: false,
                            gray: 0.08,
                        });
                    }
                }
            }
            MdEvent::Rule => {
                flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                out.push(PdfLine {
                    text: String::new(),
                    font: PdfFont::Regular,
                    size: 10.0,
                    leading: 10.0,
                    indent: 0.0,
                    space_before: 4.0,
                    quote_bar: false,
                    rule: true,
                    gray: 0.72,
                });
            }
            MdEvent::TaskListMarker(checked) => {
                if let Some(p) = pending_prefix.as_mut() {
                    *p = if checked { "[x] ".into() } else { "[ ] ".into() };
                }
            }
            MdEvent::Text(t) | MdEvent::Code(t) => {
                buf.push_str(&t);
            }
            MdEvent::SoftBreak => {
                if in_code {
                    buf.push('\n');
                } else if !buf.ends_with(' ') {
                    buf.push(' ');
                }
            }
            MdEvent::HardBreak => {
                if in_table_cell {
                    buf.push(' ');
                } else {
                    flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
                }
            }
            _ => {}
        }
    }
    flush_buf(out, &mut buf, heading, in_code, quote_depth, list_stack.len(), &mut pending_prefix, content_w);
}

fn page_dimensions(orientation: Orientation) -> (f32, f32) {
    match orientation {
        Orientation::Landscape => (792.0, 612.0),
        Orientation::Auto | Orientation::Portrait => (612.0, 792.0),
    }
}

fn paginate_lines(lines: Vec<PdfLine>, usable_h: f32) -> Vec<Vec<PdfLine>> {
    let mut pages: Vec<Vec<PdfLine>> = Vec::new();
    let mut cur: Vec<PdfLine> = Vec::new();
    let mut used = 0.0_f32;
    for line in lines {
        let need = line.space_before + line.leading;
        if !cur.is_empty() && used + need > usable_h {
            pages.push(std::mem::take(&mut cur));
            used = 0.0;
            // Drop pure blank spacer lines at the very top of a new page.
            if line.text.is_empty() && !line.rule {
                continue;
            }
        }
        let step = if cur.is_empty() {
            line.leading
        } else {
            line.space_before + line.leading
        };
        used += step;
        cur.push(line);
    }
    if !cur.is_empty() || pages.is_empty() {
        pages.push(cur);
    }
    pages
}

fn count_text_pages(job: &TextJob, orientation: Orientation) -> usize {
    let (page_w, page_h) = page_dimensions(orientation);
    let margin_x = 54.0;
    let header_y = 54.0;
    let footer_y = 50.0;
    let content_w = page_w - margin_x * 2.0;
    let usable_h = page_h - header_y - footer_y;
    paginate_lines(layout_text_lines(job, content_w), usable_h).len()
}

fn build_text_pdf(
    job: &TextJob,
    orientation: Orientation,
    selected_pages: Option<&[usize]>,
) -> Result<Vec<u8>, String> {
    let (page_w, page_h) = page_dimensions(orientation);
    let margin_x = 54.0_f32;
    let top_y = page_h - 54.0;
    let footer_y = 50.0_f32;
    let content_w = page_w - margin_x * 2.0;
    let usable_h = top_y - footer_y;

    let all_pages = paginate_lines(layout_text_lines(job, content_w), usable_h);
    let total_pages = all_pages.len();
    let keep_indices: Vec<usize> = match selected_pages {
        Some(list) => {
            for &p in list {
                if p == 0 || p > total_pages {
                    return Err(format!("Page {p} is past the last page ({total_pages})."));
                }
            }
            list.iter().map(|&p| p - 1).collect()
        }
        None => (0..total_pages).collect(),
    };

    let mut doc = lopdf::Document::with_version("1.4");
    let pages_id = doc.new_object_id();
    let f_reg = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let f_bold = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica-Bold",
        "Encoding" => "WinAnsiEncoding",
    });
    let f_mono = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Courier",
        "Encoding" => "WinAnsiEncoding",
    });
    let resources = dictionary! {
        "Font" => dictionary! {
            "F1" => f_reg,
            "F2" => f_bold,
            "F3" => f_mono,
        },
    };
    let resources_id = doc.add_object(resources);

    let header_title = pdf_escape_winansi(&sanitize_job_title(&job.title));
    let mut kids = Vec::with_capacity(keep_indices.len());
    for page_idx in keep_indices {
        let lines = &all_pages[page_idx];
        let mut s = String::with_capacity(2048);

        // Quiet header
        let hdr_y = page_h - 32.0;
        s.push_str(&format!(
            "0.45 g\nBT /F1 8 Tf {margin_x:.2} {hdr_y:.2} Td ({header_title}) Tj ET\n"
        ));
        let rule_y = page_h - 39.0;
        s.push_str(&format!(
            "0.84 G 0.5 w {margin_x:.2} {rule_y:.2} m {:.2} {rule_y:.2} l S\n",
            page_w - margin_x
        ));

        let mut cursor_y = top_y;
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                cursor_y -= line.space_before;
            }
            if line.rule {
                let ry = cursor_y - 4.0;
                s.push_str(&format!(
                    "0.75 G 0.6 w {margin_x:.2} {ry:.2} m {:.2} {ry:.2} l S\n",
                    page_w - margin_x
                ));
                cursor_y -= line.leading;
                continue;
            }
            if line.quote_bar {
                let bx = margin_x + line.indent - 8.0;
                let y0 = cursor_y;
                let y1 = cursor_y - line.leading;
                s.push_str(&format!("0.75 G 1.5 w {bx:.2} {y0:.2} m {bx:.2} {y1:.2} l S\n"));
            }
            if !line.text.is_empty() {
                let baseline = cursor_y - line.size;
                let x = margin_x + line.indent;
                let escaped = pdf_escape_winansi(&line.text);
                s.push_str(&format!(
                    "{:.2} g\nBT {} {:.2} Tf {x:.2} {baseline:.2} Td ({escaped}) Tj ET\n",
                    line.gray,
                    line.font.resource(),
                    line.size
                ));
            }
            cursor_y -= line.leading;
        }

        // Quiet footer
        let foot_label = format!("Page {} of {total_pages}", page_idx + 1);
        let foot_w = measure_width(&foot_label, PdfFont::Regular, 8.0);
        let foot_x = page_w - margin_x - foot_w;
        s.push_str(&format!(
            "0.45 g\nBT /F1 8 Tf {foot_x:.2} 28.00 Td ({foot_label}) Tj ET\n"
        ));

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(s.as_bytes())
            .map_err(|e| format!("Couldn’t compress PDF page: {e}"))?;
        let compressed = enc
            .finish()
            .map_err(|e| format!("Couldn’t compress PDF page: {e}"))?;
        let content_id = doc.add_object(Stream::new(
            dictionary! { "Filter" => "FlateDecode" },
            compressed,
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        kids.push(page_id.into());
    }

    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => count,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);

    let mut out = Vec::new();
    doc.save_to(&mut out)
        .map_err(|e| format!("Couldn’t write PDF: {e}"))?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Dialog UI — split live paper preview + calm aligned inspector rail
// ---------------------------------------------------------------------------

const INSPECTOR_W: f32 = 324.;
const LABEL_W: f32 = 78.;

fn seg_bg(t: &Theme) -> Color {
    if t.light {
        color("#ffffff")
    } else {
        color("#2b2f3f")
    }
}

fn seg_btn(t: &Theme, key: &'static str, label: &'static str, active: bool) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .checked(active)
        .cursor(Cursor::Pointer)
        .grow(1.)
        .h(26.)
        .px(5.)
        .center()
        .radius(6.)
        .fill(if active { seg_bg(t) } else { Color::TRANSPARENT })
        .shadow(
            if active { 1. } else { 0. },
            if active { 3. } else { 0. },
            if active {
                color(if t.light { "#0f111a18" } else { "#00000040" })
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(if active { seg_bg(t) } else { t.hover })
        .press_scale(0.97)
        .press_motion(ui::ease(0.08), ui::ease(0.14))
        .child(t.label(
            label,
            12.5,
            if active { 600. } else { 400. },
            if active { t.ink } else { t.muted },
        ))
}

fn seg_icon_btn(
    t: &Theme,
    key: &'static str,
    label: &'static str,
    icon_el: El,
    active: bool,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .help_delay(0.4)
        .focusable(true)
        .checked(active)
        .cursor(Cursor::Pointer)
        .grow(1.)
        .h(26.)
        .center()
        .gap(5.)
        .radius(6.)
        .fill(if active { seg_bg(t) } else { Color::TRANSPARENT })
        .shadow(
            if active { 1. } else { 0. },
            if active { 3. } else { 0. },
            if active {
                color(if t.light { "#0f111a18" } else { "#00000040" })
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(if active { seg_bg(t) } else { t.hover })
        .press_scale(0.97)
        .press_motion(ui::ease(0.08), ui::ease(0.14))
        .child(icon_el)
}

fn seg_group(t: &Theme, children: impl IntoIterator<Item = El>) -> El {
    let mut track = row()
        .grow(1.)
        .gap(2.)
        .padding(3.)
        .radius(8.)
        .fill(t.field);
    for child in children {
        track = track.child(child);
    }
    track
}

fn field_row(t: &Theme, label: &'static str, control: El) -> El {
    row()
        .w_full()
        .center_y()
        .gap(10.)
        .child(t.label(label, 12.5, 500., t.muted).w(LABEL_W))
        .child(control)
}

fn sheet_glyph(w: f32, h: f32, c: Color) -> El {
    el().size(w, h).radius(1.5).border(1.4, c)
}

fn sheet_summary(dlg: &DialogState, copies: u32, is_save_pdf: bool) -> String {
    let pages = effective_pages(dlg).len().max(1);
    let mut parts = Vec::new();
    if is_save_pdf {
        parts.push(if pages == 1 {
            "1 page".into()
        } else {
            format!("{pages} pages")
        });
    } else {
        let per_copy = if dlg.duplex == Duplex::Off {
            pages
        } else {
            pages.div_ceil(2)
        };
        let sheets = per_copy * copies.max(1) as usize;
        parts.push(if sheets == 1 {
            "1 sheet".into()
        } else {
            format!("{sheets} sheets")
        });
        if dlg.duplex != Duplex::Off && pages > 1 {
            parts.push("two-sided".into());
        }
    }
    if dlg.dirty_pdf {
        parts.push("with edits".into());
    }
    parts.join(" · ")
}

pub(crate) fn dialog(s: &State, t: &Theme, w: f32, h: f32) -> Option<El> {
    let dlg = s.print_dialog.as_ref()?;
    let total_w = (w - 48.).clamp(560., 940.);
    let total_h = (h - 48.).clamp(380., 640.);
    let rail_w = if total_w < 700. { 296. } else { INSPECTOR_W };
    let ctrl_w = (rail_w - 40. - LABEL_W - 10.).max(140.);
    let preview_w = (total_w - rail_w - 1.).max(240.);
    let preview_pad = 28.;
    let pages = effective_pages(dlg);
    let page_total = pages.len().max(1);
    let pos = dlg.preview_pos.min(page_total - 1);
    let is_save_pdf = matches!(dlg.destination, Destination::SavePdf);

    // ---- Left column: live paper preview well ----
    let bottom_reserve = if page_total > 1 { 52. } else { 0. };
    let inner_pw = (preview_w - preview_pad * 2.).max(140.);
    let inner_ph = (total_h - bottom_reserve - preview_pad * 2.).max(140.);
    let mut well = col()
        .key("print-preview-well")
        .size(preview_w, total_h)
        .fill(t.desk);
    let mut stage_area = col()
        .size(preview_w, total_h - bottom_reserve)
        .center();

    if let Some((ref px, iw, ih)) = dlg.preview_px {
        let fit = (inner_pw / iw.max(1.)).min(inner_ph / ih.max(1.));
        let dw = (iw * fit).round().max(1.);
        let dh = (ih * fit).round().max(1.);
        let paper = el()
            .key("print-preview-sheet")
            .size(dw, dh)
            .radius(2.)
            .fill(color("#ffffff"))
            .shadow(
                10.,
                28.,
                color(if t.light { "#12131c28" } else { "#00000068" }),
            )
            .opacity(if dlg.preview_loading { 0.72 } else { 1.0 })
            .clip_rounded(2.)
            .child(el().size(dw, dh).pixels(px));
        stage_area = stage_area.child(paper);
    } else if let Some(ref err) = dlg.preview_error {
        stage_area = stage_area.child(
            col()
                .size(inner_pw.min(260.), 180.)
                .center()
                .gap(8.)
                .child(t.icon(&s.icons.file_text, 24., t.soft))
                .child(t.label(err, 12.5, 400., t.muted).w(220.).wrap()),
        );
    } else {
        // Calm initial blank paper placeholder matching orientation.
        let (pw, ph) = if dlg.orientation == Orientation::Landscape {
            let s = (inner_pw / 792.).min(inner_ph / 612.);
            ((792. * s).round(), (612. * s).round())
        } else {
            let s = (inner_pw / 612.).min(inner_ph / 792.);
            ((612. * s).round(), (792. * s).round())
        };
        stage_area = stage_area.child(
            col()
                .size(pw, ph)
                .center()
                .radius(2.)
                .fill(color("#ffffff"))
                .shadow(
                    10.,
                    28.,
                    color(if t.light { "#12131c24" } else { "#00000058" }),
                )
                .child(t.label("Preparing preview…", 12.5, 400., color("#6b6d7a"))),
        );
    }
    well = well.child(stage_area);

    if page_total > 1 {
        let can_prev = pos > 0;
        let can_next = pos + 1 < page_total;
        let pill = row()
            .key("print-page-nav")
            .h(32.)
            .px(4.)
            .gap(2.)
            .center_y()
            .radius(16.)
            .fill(if t.light {
                color("#fffffff0")
            } else {
                color("#1a1d28e8")
            })
            .border(1., t.edge)
            .shadow(4., 14., color("#00000028"))
            .child(
                row()
                    .key("print-preview-prev")
                    .role("button")
                    .label("Previous page")
                    .focusable(can_prev)
                    .disabled(!can_prev)
                    .size(24., 24.)
                    .center()
                    .radius(12.)
                    .cursor(if can_prev {
                        Cursor::Pointer
                    } else {
                        Cursor::Default
                    })
                    .hover(if can_prev { t.hover } else { Color::TRANSPARENT })
                    .on_press(|s: &mut State, _tx: &mut Tx| step_preview(s, -1))
                    .child(t.icon(
                        &s.icons.chevron_left,
                        14.,
                        if can_prev { t.ink } else { t.soft },
                    )),
            )
            .child(
                row()
                    .min_w(54.)
                    .px(6.)
                    .center()
                    .child(t.number(format!("{} / {page_total}", pos + 1), t.ink)),
            )
            .child(
                row()
                    .key("print-preview-next")
                    .role("button")
                    .label("Next page")
                    .focusable(can_next)
                    .disabled(!can_next)
                    .size(24., 24.)
                    .center()
                    .radius(12.)
                    .cursor(if can_next {
                        Cursor::Pointer
                    } else {
                        Cursor::Default
                    })
                    .hover(if can_next { t.hover } else { Color::TRANSPARENT })
                    .on_press(|s: &mut State, _tx: &mut Tx| step_preview(s, 1))
                    .child(t.icon(
                        &s.icons.chevron_right,
                        14.,
                        if can_next { t.ink } else { t.soft },
                    )),
            );
        well = well.child(
            row()
                .w(preview_w)
                .center()
                .absolute(0., total_h - 46.)
                .child(pill),
        );
    }

    // ---- Right column: calm aligned inspector rail ----
    let dest_label = match &dlg.destination {
        Destination::SavePdf => "Save as PDF".to_string(),
        Destination::Printer(name) => name.clone(),
    };
    let dest_icon = match &dlg.destination {
        Destination::SavePdf => &s.icons.save,
        Destination::Printer(_) => &s.icons.printer,
    };
    let no_printers_note = match &dlg.printers {
        PrinterLoad::Loading => Some("Looking for printers…"),
        PrinterLoad::Loaded { printers, .. } if printers.is_empty() => Some("No printers found"),
        PrinterLoad::Unavailable(_) => Some("No printers available"),
        PrinterLoad::Loaded { .. } => None,
    };

    let mut dest_col = col().grow(1.).gap(5.).child(
        row()
            .key("print-dest-btn")
            .role("button")
            .label("Destination")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(34.)
            .px(10.)
            .gap(8.)
            .center_y()
            .radius(8.)
            .fill(t.field)
            .border(1., t.line)
            .hover(t.hover)
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Some(d) = s.print_dialog.as_mut() {
                    d.dest_menu_open = !d.dest_menu_open;
                }
                tx.animated();
            })
            .child(t.icon(dest_icon, 14., t.muted))
            .child(
                t.label(dest_label, 13., 500., t.ink)
                    .max_w((ctrl_w - 58.).max(80.))
                    .truncate_middle(),
            )
            .child(el().grow(1.))
            .child(
                el().size(13., 13.)
                    .rotate(std::f32::consts::FRAC_PI_2)
                    .pixels(&s.icons.chevron_right)
                    .pixels_tint(t.soft),
            ),
    );
    if let Some(note) = no_printers_note
        && !dlg.dest_menu_open
    {
        dest_col = dest_col.child(t.label(note, 11.5, 400., t.soft));
    }

    if dlg.dest_menu_open {
        let mut menu = col()
            .key("print-dest-menu")
            .w_full()
            .padding(4.)
            .gap(2.)
            .radius(9.)
            .fill(if t.light {
                color("#ffffff")
            } else {
                color("#171a24")
            })
            .border(1., t.edge)
            .shadow(6., 20., color("#00000038"));

        if let PrinterLoad::Loaded { printers, default } = &dlg.printers {
            if !printers.is_empty() {
                for (i, name) in printers.iter().enumerate() {
                    let selected = matches!(&dlg.destination, Destination::Printer(n) if n == name);
                    let is_default = default.as_deref() == Some(name.as_str());
                    let chosen = name.clone();
                    let mut item = row()
                        .key(format!("printer-{i}"))
                        .role("button")
                        .label(name.clone())
                        .focusable(true)
                        .checked(selected)
                        .cursor(Cursor::Pointer)
                        .w_full()
                        .h(30.)
                        .px(8.)
                        .gap(7.)
                        .center_y()
                        .radius(6.)
                        .fill(if selected {
                            t.active_bg
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(if selected { t.active_bg } else { t.hover })
                        .on_press(move |s: &mut State, _tx: &mut Tx| {
                            if let Some(d) = s.print_dialog.as_mut() {
                                d.destination = Destination::Printer(chosen.clone());
                                d.dest_menu_open = false;
                                d.error = None;
                            }
                        })
                        .child(t.icon(&s.icons.printer, 13.5, if selected { t.ink } else { t.soft }))
                        .child(
                            t.label(name, 12.5, if selected { 600. } else { 400. }, t.ink)
                                .max_w((ctrl_w - 92.).max(60.))
                                .truncate_middle(),
                        )
                        .child(el().grow(1.));
                    if is_default {
                        item = item.child(t.label("Default", 11., 500., t.soft));
                    }
                    if selected {
                        item = item.child(t.icon(&s.icons.check, 13., t.accent));
                    }
                    menu = menu.child(item);
                }
                menu = menu.child(el().w_full().h(1.).my(2.).fill(t.line));
            }
        }
        menu = menu.child(
            row()
                .key("printer-save-pdf")
                .role("button")
                .label("Save as PDF")
                .focusable(true)
                .checked(is_save_pdf)
                .cursor(Cursor::Pointer)
                .w_full()
                .h(30.)
                .px(8.)
                .gap(7.)
                .center_y()
                .radius(6.)
                .fill(if is_save_pdf {
                    t.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(if is_save_pdf { t.active_bg } else { t.hover })
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    if let Some(d) = s.print_dialog.as_mut() {
                        d.destination = Destination::SavePdf;
                        d.dest_menu_open = false;
                        d.error = None;
                    }
                })
                .child(t.icon(&s.icons.save, 13.5, if is_save_pdf { t.ink } else { t.soft }))
                .child(t.label("Save as PDF", 12.5, if is_save_pdf { 600. } else { 400. }, t.ink))
                .child(el().grow(1.))
                .child(if is_save_pdf {
                    t.icon(&s.icons.check, 13., t.accent)
                } else {
                    el().size(13., 13.)
                }),
        );
        dest_col = dest_col.child(menu);
    }

    let mut form = col()
        .w_full()
        .gap(14.)
        .child(
            row()
                .w_full()
                .gap(10.)
                .child(
                    row()
                        .w(LABEL_W)
                        .h(34.)
                        .center_y()
                        .child(t.label("Destination", 12.5, 500., t.muted)),
                )
                .child(dest_col),
        );

    // Pages (PDF & Text)
    if matches!(dlg.kind, Kind::Pdf | Kind::Text) {
        let mut scopes = vec![seg_btn(t, "print-pages-all", "All", dlg.page_scope == PageScope::All)
            .on_press(|s: &mut State, _tx: &mut Tx| {
                if let Some(d) = s.print_dialog.as_mut() {
                    d.page_scope = PageScope::All;
                    d.error = None;
                }
                request_preview(s);
            })];
        if dlg.kind == Kind::Pdf {
            scopes.push(
                seg_btn(
                    t,
                    "print-pages-current",
                    "Current",
                    dlg.page_scope == PageScope::Current,
                )
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    if let Some(d) = s.print_dialog.as_mut() {
                        d.page_scope = PageScope::Current;
                        d.preview_pos = 0;
                        d.error = None;
                    }
                    request_preview(s);
                }),
            );
        }
        scopes.push(
            seg_btn(
                t,
                "print-pages-range",
                "Custom",
                dlg.page_scope == PageScope::Range,
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Some(d) = s.print_dialog.as_mut() {
                    d.page_scope = PageScope::Range;
                    d.error = None;
                }
                tx.focus("print-range-input", false);
                request_preview(s);
            }),
        );
        form = form.child(field_row(t, "Pages", seg_group(t, scopes)));

        if dlg.page_scope == PageScope::Range {
            let placeholder = match dlg.total_pages {
                Some(n) if n > 1 => format!("e.g. 1-{}, {n}", n.min(3)),
                _ => "e.g. 1-3, 5".into(),
            };
            form = form.child(field_row(
                t,
                "",
                row()
                    .grow(1.)
                    .h(32.)
                    .px(10.)
                    .center_y()
                    .radius(8.)
                    .fill(t.field)
                    .child(
                        text_input(
                            &dlg.range_input,
                            ui::sans(13., 400.).lh(20.).features("'tnum' 1"),
                        )
                        .key("print-range-input")
                        .label("Page range")
                        .single_line()
                        .grow(1.)
                        .h(26.)
                        .py(3.)
                        .color(t.ink)
                        .placeholder(placeholder, t.soft)
                        .on_edit_opt(|s: &mut State| {
                            s.print_dialog.as_mut().map(|p| &mut p.range_input)
                        })
                        .on_input_change(|s: &mut State, _| {
                            let valid = if let Some(d) = s.print_dialog.as_mut() {
                                d.error = None;
                                match d.total_pages {
                                    Some(total) => parse_page_range(&d.range_input.text, total).is_ok(),
                                    None => parse_page_range_unbounded(&d.range_input.text).is_ok(),
                                }
                            } else {
                                false
                            };
                            if valid {
                                request_preview(s);
                            }
                        })
                        .on_submit(|s: &mut State, tx: &mut Tx| {
                            if can_primary_now(s) {
                                run_primary(s, tx);
                            }
                        }),
                    ),
            ));
        }
    }

    // Copies (only when printing to a physical printer)
    if !is_save_pdf {
        let copies_control = row()
            .center_y()
            .padding(3.)
            .gap(2.)
            .radius(8.)
            .fill(t.field)
            .child(
                row()
                    .key("print-copies-dec")
                    .role("button")
                    .label("Fewer copies")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(26., 26.)
                    .center()
                    .radius(6.)
                    .hover(t.hover)
                    .on_press(|s: &mut State, _tx: &mut Tx| {
                        if let Some(d) = s.print_dialog.as_mut() {
                            let next = d
                                .copies
                                .text
                                .trim()
                                .parse::<u32>()
                                .unwrap_or(1)
                                .saturating_sub(1)
                                .max(1);
                            d.copies = TextEdit::new(next.to_string());
                            d.error = None;
                        }
                    })
                    .child(t.icon(&s.icons.minus, 13., t.muted)),
            )
            .child(
                text_input(&dlg.copies, ui::sans(13., 500.).lh(20.).features("'tnum' 1"))
                    .key("print-copies")
                    .label("Copies")
                    .single_line()
                    .w(36.)
                    .h(26.)
                    .px(4.)
                    .py(3.)
                    .color(t.ink)
                    .on_edit_opt(|s: &mut State| s.print_dialog.as_mut().map(|p| &mut p.copies))
                    .on_input_change(|s: &mut State, _| {
                        if let Some(d) = s.print_dialog.as_mut() {
                            d.error = None;
                        }
                    })
                    .on_submit(|s: &mut State, tx: &mut Tx| {
                        if can_primary_now(s) {
                            run_primary(s, tx);
                        }
                    }),
            )
            .child(
                row()
                    .key("print-copies-inc")
                    .role("button")
                    .label("More copies")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(26., 26.)
                    .center()
                    .radius(6.)
                    .hover(t.hover)
                    .on_press(|s: &mut State, _tx: &mut Tx| {
                        if let Some(d) = s.print_dialog.as_mut() {
                            let next = d
                                .copies
                                .text
                                .trim()
                                .parse::<u32>()
                                .unwrap_or(1)
                                .saturating_add(1)
                                .min(MAX_COPIES);
                            d.copies = TextEdit::new(next.to_string());
                            d.error = None;
                        }
                    })
                    .child(t.icon(&s.icons.plus, 13., t.muted)),
            );
        form = form.child(field_row(t, "Copies", copies_control));
    }

    // Orientation with crisp miniature sheet glyphs
    form = form.child(field_row(
        t,
        "Orientation",
        seg_group(
            t,
            [
                seg_btn(t, "print-orient-auto", "Auto", dlg.orientation == Orientation::Auto)
                    .on_press(|s: &mut State, _tx: &mut Tx| {
                        refresh_text_page_count(s, Orientation::Auto);
                    }),
                seg_icon_btn(
                    t,
                    "print-orient-port",
                    "Portrait",
                    sheet_glyph(
                        9.,
                        12.,
                        if dlg.orientation == Orientation::Portrait {
                            t.ink
                        } else {
                            t.muted
                        },
                    ),
                    dlg.orientation == Orientation::Portrait,
                )
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    refresh_text_page_count(s, Orientation::Portrait);
                }),
                seg_icon_btn(
                    t,
                    "print-orient-land",
                    "Landscape",
                    sheet_glyph(
                        12.,
                        9.,
                        if dlg.orientation == Orientation::Landscape {
                            t.ink
                        } else {
                            t.muted
                        },
                    ),
                    dlg.orientation == Orientation::Landscape,
                )
                .on_press(|s: &mut State, _tx: &mut Tx| {
                    refresh_text_page_count(s, Orientation::Landscape);
                }),
            ],
        ),
    ));

    // Scale (PDF & Image)
    if matches!(dlg.kind, Kind::Pdf | Kind::Image) {
        form = form.child(field_row(
            t,
            "Scale",
            seg_group(
                t,
                [
                    seg_btn(t, "print-scale-fit", "Fit page", dlg.scale == ScaleMode::Fit)
                        .on_press(|s: &mut State, _tx: &mut Tx| {
                            if let Some(d) = s.print_dialog.as_mut() {
                                d.scale = ScaleMode::Fit;
                            }
                            request_preview(s);
                        }),
                    seg_btn(
                        t,
                        "print-scale-actual",
                        "Actual size",
                        dlg.scale == ScaleMode::Actual,
                    )
                    .on_press(|s: &mut State, _tx: &mut Tx| {
                        if let Some(d) = s.print_dialog.as_mut() {
                            d.scale = ScaleMode::Actual;
                        }
                        request_preview(s);
                    }),
                ],
            ),
        ));
    }

    // Two-sided (only when printing to a physical printer)
    if !is_save_pdf {
        form = form.child(field_row(
            t,
            "Two-sided",
            seg_group(
                t,
                [
                    (Duplex::Off, "print-duplex-off", "Off"),
                    (Duplex::LongEdge, "print-duplex-long", "Long"),
                    (Duplex::ShortEdge, "print-duplex-short", "Short"),
                ]
                .into_iter()
                .map(|(val, key, lbl)| {
                    seg_btn(t, key, lbl, dlg.duplex == val).on_press(
                        move |s: &mut State, _tx: &mut Tx| {
                            if let Some(d) = s.print_dialog.as_mut() {
                                d.duplex = val;
                            }
                        },
                    )
                }),
            ),
        ));
    }

    let validation = if is_save_pdf {
        validate_pages_only(dlg).map(|p| (1, p))
    } else {
        validate_copies_and_pages(dlg)
    };
    let copies_num = dlg.copies.text.trim().parse::<u32>().unwrap_or(1).clamp(1, MAX_COPIES);
    let display_error = dlg.error.as_deref().or_else(|| match &validation {
        Err(msg) if dlg.page_scope == PageScope::Range && !dlg.range_input.text.is_empty() => {
            Some(msg.as_str())
        }
        Err(msg)
            if !is_save_pdf
                && dlg
                    .copies
                    .text
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .is_none_or(|n| !(1..=MAX_COPIES).contains(&n)) =>
        {
            Some(msg.as_str())
        }
        _ => None,
    });
    let primary_enabled = can_primary_now(s);
    let primary_label = if dlg.submitting {
        if is_save_pdf { "Saving…" } else { "Printing…" }
    } else if is_save_pdf {
        "Save PDF…"
    } else {
        "Print"
    };
    let primary_btn = row()
        .key("print-submit")
        .role("button")
        .label(primary_label)
        .focusable(primary_enabled)
        .disabled(!primary_enabled)
        .cursor(if primary_enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .h(34.)
        .px(16.)
        .center()
        .radius(8.)
        .fill(if primary_enabled {
            t.action_bg
        } else {
            t.field
        })
        .hover(if primary_enabled {
            t.action_hover
        } else {
            t.field
        })
        .press_scale(0.97)
        .press_motion(ui::ease(0.08), ui::ease(0.14))
        .on_press(|s: &mut State, tx: &mut Tx| {
            if can_primary_now(s) {
                run_primary(s, tx);
            }
        })
        .child(t.label(
            primary_label,
            13.,
            600.,
            if primary_enabled {
                t.action_ink
            } else {
                t.soft
            },
        ));

    let cancel_btn = row()
        .key("print-cancel")
        .role("button")
        .label("Cancel")
        .help(format!("Close (Esc) · {PRINT_KEY_LABEL}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(34.)
        .px(12.)
        .center()
        .radius(8.)
        .hover(t.hover)
        .on_press(close)
        .child(t.label("Cancel", 13., 500., t.muted));

    let mut rail = col()
        .key("print-inspector")
        .size(rail_w, total_h)
        .fill(t.stage)
        .child(
            row()
                .w_full()
                .px(20.)
                .pt(18.)
                .pb(14.)
                .center_y()
                .gap(8.)
                .child(
                    col()
                        .grow(1.)
                        .gap(1.)
                        .child(t.label("Print", 16.5, 600., t.ink))
                        .child(
                            t.label(&dlg.title, 12., 400., t.soft)
                                .max_w(rail_w - 84.)
                                .truncate_middle(),
                        ),
                )
                .child(
                    t.icon_btn("print-close", "Close (Esc)", &s.icons.x, false)
                        .size(28., 28.)
                        .on_press(close),
                ),
        )
        .child(
            col()
                .key("print-body")
                .grow(1.)
                .w_full()
                .px(20.)
                .pb(12.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(form),
        );

    let mut footer = col()
        .w_full()
        .px(20.)
        .pt(12.)
        .pb(16.)
        .gap(10.);
    if let Some(err) = display_error {
        footer = footer.child(t.label(err, 12., 400., t.bad).w(rail_w - 40.).wrap());
    }
    footer = footer.child(
        row()
            .w_full()
            .center_y()
            .gap(8.)
            .child(
                t.label(sheet_summary(dlg, copies_num, is_save_pdf), 12., 400., t.soft)
                    .max_w(120.)
                    .truncate_middle(),
            )
            .child(el().grow(1.))
            .child(cancel_btn)
            .child(primary_btn),
    );
    rail = rail.child(el().w_full().h(1.).fill(t.line)).child(footer);

    let panel = ui::floating(row().key("print-dialog"))
        .modal(true, |s: &mut State| s.print_dialog = None)
        .on_escape(close)
        .size(total_w, total_h)
        .radius(14.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(18., 48., color("#00000070"))
        .clip_rounded(14.)
        .child(well)
        .child(el().w(1.).h(total_h).fill(t.line))
        .child(rail);

    Some(
        col()
            .key("print-backdrop")
            .size(w, h)
            .absolute(0., 0.)
            .center()
            .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
            .child(panel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_copies_validates_bounds() {
        assert_eq!(parse_copies("1").unwrap(), 1);
        assert_eq!(parse_copies(" 12 ").unwrap(), 12);
        assert_eq!(parse_copies("99").unwrap(), 99);
        assert!(parse_copies("").is_err());
        assert!(parse_copies("0").is_err());
        assert!(parse_copies("100").is_err());
        assert!(parse_copies("-2").is_err());
        assert!(parse_copies("abc").is_err());
    }

    #[test]
    fn parse_page_range_handles_valid_and_invalid_inputs() {
        assert_eq!(parse_page_range("1", 5).unwrap(), vec![1]);
        assert_eq!(parse_page_range("1-3, 5", 5).unwrap(), vec![1, 2, 3, 5]);
        // Unsorted and overlapping ranges deduplicate and sort cleanly.
        assert_eq!(parse_page_range("5, 2-4, 3, 1-2", 6).unwrap(), vec![1, 2, 3, 4, 5]);
        assert_eq!(format_page_ranges(&[1, 2, 3, 5, 7, 8, 9]), "1-3,5,7-9");
        assert_eq!(format_page_ranges(&[4]), "4");

        // Error cases
        assert!(parse_page_range("", 5).is_err());
        assert!(parse_page_range("   ", 5).is_err());
        assert!(parse_page_range("0", 5).is_err());
        assert!(parse_page_range("0-2", 5).is_err());
        assert!(parse_page_range("4-2", 5).is_err());
        assert!(parse_page_range("6", 5).is_err());
        assert!(parse_page_range("1-6", 5).is_err());
        assert!(parse_page_range("-3", 5).is_err());
        assert!(parse_page_range("3-", 5).is_err());
        assert!(parse_page_range("1,,3", 5).is_err());
        assert!(parse_page_range("1-2-3", 5).is_err());
        assert!(parse_page_range("one", 5).is_err());
        assert!(parse_page_range("1", 0).is_err());
    }

    #[test]
    fn parse_lpstat_outputs() {
        let e_out = "\nHP_LaserJet_Pro\n  Office-Color\n-ignored\nHP_LaserJet_Pro\n";
        assert_eq!(
            parse_lpstat_printers_e(e_out),
            vec!["HP_LaserJet_Pro", "Office-Color"]
        );

        let a_out = "\
HP_LaserJet accepting requests since Thu 01 Jan 2026 10:00:00 AM UTC
Broken_Printer not accepting requests since Thu 01 Jan 2026 10:00:00 AM UTC
Canon_MF accepting requests since Thu 01 Jan 2026 10:00:00 AM UTC
";
        assert_eq!(
            parse_lpstat_printers_a(a_out),
            vec!["HP_LaserJet", "Canon_MF"]
        );

        assert_eq!(
            parse_lpstat_default("system default destination: HP_LaserJet_Pro\n"),
            Some("HP_LaserJet_Pro".into())
        );
        assert_eq!(parse_lpstat_default("no system default destination\n"), None);
        assert_eq!(parse_lpstat_default(""), None);
    }

    #[test]
    fn build_lp_args_guards_filenames_and_sets_options() {
        let args = PrintArgs {
            printer: Some("HP_LaserJet".into()),
            title: "Report\n2026".into(),
            copies: 3,
            page_ranges: Some("1-3,5".into()),
            orientation: Orientation::Landscape,
            duplex: Duplex::LongEdge,
            scale: ScaleMode::Fit,
            is_image: false,
        };
        let argv: Vec<String> = build_lp_args(&args, Path::new("-weird-name.pdf"))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            vec![
                "-d",
                "HP_LaserJet",
                "-t",
                "Report 2026",
                "-n",
                "3",
                "-o",
                "page-ranges=1-3,5",
                "-o",
                "orientation-requested=4",
                "-o",
                "sides=two-sided-long-edge",
                "-o",
                "fit-to-page",
                "--",
                "-weird-name.pdf",
            ]
        );

        let img_args = PrintArgs {
            printer: Some("-bad".into()),
            title: "".into(),
            copies: 1,
            page_ranges: None,
            orientation: Orientation::Auto,
            duplex: Duplex::Off,
            scale: ScaleMode::Actual,
            is_image: true,
        };
        let img_argv: Vec<String> = build_lp_args(&img_args, Path::new("/tmp/photo.pdf"))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(!img_argv.contains(&"-d".into()));
        assert!(!img_argv.contains(&"-n".into()));
        assert!(img_argv.contains(&"sides=one-sided".into()));
        assert!(img_argv.contains(&"scaling=100".into()));
        assert_eq!(&img_argv[img_argv.len() - 2..], &["--", "/tmp/photo.pdf"]);
    }

    #[test]
    fn text_pdf_escapes_paginates_wraps_and_supports_code_and_markdown() {
        let escaped = pdf_escape_winansi("Hello (world) \\ “quoted” — ok");
        assert_eq!(escaped, "Hello \\(world\\) \\\\ \"quoted\" - ok");

        let long_body = (0..120)
            .map(|i| format!("Line {i}: (paren) \\ slash — {}", "longtoken".repeat(12)))
            .collect::<Vec<_>>()
            .join("\n");
        let plain_job = TextJob {
            title: "Long Report.txt".into(),
            source: TextSource::Plain(long_body),
            truncated: false,
        };
        let bytes = build_text_pdf(&plain_job, Orientation::Portrait, None).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        let total = doc.get_pages().len();
        assert!(total >= 3, "expected multi-page PDF, got {total}");

        // Subset page range selection matches exact count.
        let subset = build_text_pdf(&plain_job, Orientation::Portrait, Some(&[1, 3])).unwrap();
        let subset_doc = lopdf::Document::load_mem(&subset).unwrap();
        assert_eq!(subset_doc.get_pages().len(), 2);

        // Out-of-bounds range rejected.
        assert!(build_text_pdf(&plain_job, Orientation::Portrait, Some(&[total + 1])).is_err());

        // Code job uses Courier monospace font and preserves lines cleanly.
        let code_job = TextJob {
            title: "main.rs".into(),
            source: TextSource::Code("fn main() {\n\tprintln!(\"hi\");\n}\n".into()),
            truncated: false,
        };
        let code_bytes = build_text_pdf(&code_job, Orientation::Landscape, None).unwrap();
        let code_doc = lopdf::Document::load_mem(&code_bytes).unwrap();
        assert_eq!(code_doc.get_pages().len(), 1);
        let page_id = *code_doc.get_pages().values().next().unwrap();
        let content = code_doc.get_page_content(page_id).unwrap();
        let text = String::from_utf8_lossy(&content);
        assert!(text.contains("/F3 "), "expected monospace /F3 font in code PDF");

        // Markdown job emits bold heading (/F2) and body (/F1).
        let md_job = TextJob {
            title: "notes.md".into(),
            source: TextSource::Markdown("# Title\n\n- one\n- two\n\n```rs\nlet x = 1;\n```\n".into()),
            truncated: false,
        };
        let md_bytes = build_text_pdf(&md_job, Orientation::Portrait, None).unwrap();
        let md_doc = lopdf::Document::load_mem(&md_bytes).unwrap();
        let md_page_id = *md_doc.get_pages().values().next().unwrap();
        let md_raw = md_doc.get_page_content(md_page_id).unwrap();
        let md_content = String::from_utf8_lossy(&md_raw);
        assert!(md_content.contains("/F2 "), "expected bold /F2 font for heading");
        assert!(md_content.contains("/F3 "), "expected monospace /F3 font for code block");
    }

    fn obj_f32(o: &Object) -> f32 {
        o.as_f32().unwrap_or_else(|_| o.as_i64().unwrap() as f32)
    }

    #[test]
    fn image_pdf_handles_rotation_and_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("rect.png");
        let im = image::RgbaImage::from_fn(200, 100, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, 120, 200])
        });
        im.save(&png_path).unwrap();

        // Unrotated 200x100 in Auto -> Landscape (792 x 612).
        let land_bytes = build_image_pdf(&png_path, 0, Orientation::Auto, ScaleMode::Fit).unwrap();
        let land_doc = lopdf::Document::load_mem(&land_bytes).unwrap();
        assert_eq!(land_doc.get_pages().len(), 1);
        let page_id = *land_doc.get_pages().values().next().unwrap();
        let mb = land_doc
            .get_dictionary(page_id)
            .unwrap()
            .get(b"MediaBox")
            .unwrap()
            .as_array()
            .unwrap();
        let w = obj_f32(&mb[2]);
        let h = obj_f32(&mb[3]);
        assert!(w > h, "expected landscape page for 200x100 image, got {w}x{h}");

        // Rotated 90° CW -> 100x200 in Auto -> Portrait (612 x 792).
        let port_bytes = build_image_pdf(&png_path, 1, Orientation::Auto, ScaleMode::Fit).unwrap();
        let port_doc = lopdf::Document::load_mem(&port_bytes).unwrap();
        let page_id = *port_doc.get_pages().values().next().unwrap();
        let mb = port_doc
            .get_dictionary(page_id)
            .unwrap()
            .get(b"MediaBox")
            .unwrap()
            .as_array()
            .unwrap();
        let w = obj_f32(&mb[2]);
        let h = obj_f32(&mb[3]);
        assert!(h > w, "expected portrait page after 90° rotation, got {w}x{h}");
    }

    #[test]
    fn dirty_pdf_snapshot_preserves_source_and_cleans_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.pdf");
        let dest = dir.path().join("out.pdf");

        let job_bytes = build_text_pdf(
            &TextJob {
                title: "sample.txt".into(),
                source: TextSource::Plain(
                    (0..90).map(|i| format!("Row {i}\n")).collect::<String>(),
                ),
                truncated: false,
            },
            Orientation::Portrait,
            None,
        )
        .unwrap();
        std::fs::write(&src, &job_bytes).unwrap();
        let orig_len = job_bytes.len();
        let orig_doc = lopdf::Document::load_mem(&job_bytes).unwrap();
        let orig_pages = orig_doc.get_pages().len();
        assert!(orig_pages >= 2);

        let res = execute_job(
            PreparedJob::Pdf {
                src: src.clone(),
                dirty: true,
                pages_snap: BTreeMap::new(),
                deleted_snap: HashSet::new(),
                order_snap: None,
                rotation: 1,
                selected_pages: Some(vec![1]),
            },
            OutputTarget::SavePdf(dest.clone()),
        )
        .unwrap();
        assert!(matches!(res, PrintOutcome::Saved { .. }));

        // Source file is completely untouched.
        assert_eq!(std::fs::read(&src).unwrap().len(), orig_len);
        // Saved output has 1 rotated page.
        let out_doc = lopdf::Document::load(&dest).unwrap();
        assert_eq!(out_doc.get_pages().len(), 1);
        let page_id = *out_doc.get_pages().values().next().unwrap();
        let rot = inherited_attr(&out_doc, page_id, b"Rotate")
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        assert_eq!(rot, 90);
    }

    #[test]
    fn jpeg_passthrough_and_exif_rotation_handled_safely() {
        let dir = tempfile::tempdir().unwrap();

        // Plain 8x4 RGB JPEG -> lossless DCTDecode passthrough.
        let plain = dir.path().join("plain.jpg");
        let mut raw = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut raw)
            .encode(&[200; 96], 8, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::write(&plain, &raw).unwrap();
        let pdf_bytes = build_image_pdf(&plain, 0, Orientation::Auto, ScaleMode::Fit).unwrap();
        assert!(
            pdf_bytes.windows(9).any(|w| w == b"DCTDecode"),
            "expected DCTDecode passthrough for unrotated JPEG"
        );

        // EXIF Rotate90 8x4 JPEG -> decoded & rotated to 4x8 Portrait (FlateDecode).
        let exif_path = dir.path().join("exif.jpg");
        let mut with_exif = raw.clone();
        let exif = b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        with_exif.splice(2..2, exif.iter().copied());
        std::fs::write(&exif_path, &with_exif).unwrap();
        let rotated_bytes =
            build_image_pdf(&exif_path, 0, Orientation::Auto, ScaleMode::Fit).unwrap();
        let doc = lopdf::Document::load_mem(&rotated_bytes).unwrap();
        let page_id = *doc.get_pages().values().next().unwrap();
        let mb = doc
            .get_dictionary(page_id)
            .unwrap()
            .get(b"MediaBox")
            .unwrap()
            .as_array()
            .unwrap();
        assert!(
            obj_f32(&mb[3]) > obj_f32(&mb[2]),
            "expected portrait page after applying EXIF Rotate90"
        );
    }

    #[test]
    fn can_print_filters_media_and_incomplete_docs() {
        let mut pdf = State::make_doc(1, Some(PathBuf::from("a.pdf")), "a".into(), Kind::Pdf);
        pdf.loading = false;
        assert!(!can_print(&pdf), "empty PDF should not be printable");
        pdf.data.pages.push((1, 0));
        assert!(can_print(&pdf));

        let mut img = State::make_doc(2, Some(PathBuf::from("a.png")), "a".into(), Kind::Image);
        img.loading = false;
        assert!(can_print(&img));

        let mut vid = State::make_doc(3, Some(PathBuf::from("a.mp4")), "a".into(), Kind::Video);
        vid.loading = false;
        assert!(!can_print(&vid));

        let mut aud = State::make_doc(4, Some(PathBuf::from("a.flac")), "a".into(), Kind::Audio);
        aud.loading = false;
        assert!(!can_print(&aud));

        let mut txt = State::make_doc(5, Some(PathBuf::from("a.md")), "a".into(), Kind::Text);
        txt.loading = false;
        txt.body = Some(TextEdit::new("hello"));
        assert!(can_print(&txt));
    }

    #[test]
    fn preview_sheet_composition_reflects_orientation_and_scale() {
        let wide = image::RgbaImage::from_pixel(400, 200, image::Rgba([40, 80, 120, 255]));
        let auto_img = composite_on_sheet(&wide, Orientation::Auto, ScaleMode::Fit, false);
        assert!(auto_img.width() > auto_img.height());

        let port_img = composite_on_sheet(&wide, Orientation::Portrait, ScaleMode::Fit, false);
        assert!(port_img.height() > port_img.width());

        let land_pdf = composite_on_sheet(&wide, Orientation::Landscape, ScaleMode::Fit, true);
        assert!(land_pdf.width() > land_pdf.height());

        // PDF Auto + Fit keeps native page aspect directly.
        let native_pdf = composite_on_sheet(&wide, Orientation::Auto, ScaleMode::Fit, true);
        assert_eq!(native_pdf.dimensions(), (400, 200));

        // PDF Actual zooms relative to Fit.
        let actual_pdf = composite_on_sheet(&wide, Orientation::Auto, ScaleMode::Actual, true);
        assert_ne!(actual_pdf.dimensions(), (400, 200));
    }
}
