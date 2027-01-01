//! Chrome-style PDF annotation model, coordinate transforms, simplification,
//! hit-testing, undo/redo, live stroke state, and PDF persistence.
//!
//! Canonical coordinates are normalized `[0..=1] × [0..=1]` in upright, visible
//! (CropBox + PDF `/Rotate`) page space with origin at the top-left and +Y down,
//! matching [`crate::pdf_text::PdfRect`].

pub mod pdf_io;
pub mod raster;
pub mod shape;
#[cfg(test)]
mod tests;
pub mod ui;

use crate::pdf_text::{PdfRect, rotate_rect_cw};
use lopdf::ObjectId;
use rune::Pixels;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

/// Maximum number of undo/redo commands kept per document.
pub const MAX_UNDO_STEPS: usize = 200;
/// Maximum live-stroke working bitmap budget (~2.2 MP) so pen-down allocation is instant.
/// Committed strokes are re-rasterized into tight-bbox high-DPI masks on pointer up.
pub const MAX_LIVE_PIXELS: f64 = 2_200_000.0;
/// Maximum live-stroke edge in pixels.
pub const MAX_LIVE_EDGE: f64 = 2048.0;
/// Default RDP simplification tolerance in normalized page coordinates (~0.27 pt on Letter).
pub const RDP_EPSILON_NORM: f32 = 0.00045;
/// Minimum pointer distance in normalized coords while sampling live ink (~0.45 pt on Letter).
pub const SAMPLE_MIN_DIST_NORM: f32 = 0.00075;
/// Default highlighter opacity (matches Chrome/Acrobat vibrancy under Multiply blend).
pub const HIGHLIGHT_OPACITY: f32 = 0.55;
/// Default highlighter brush stroke opacity under Multiply blend.
pub const HIGHLIGHT_INK_OPACITY: f32 = 0.50;

/// Edge center where the floating annotation toolbar docks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockEdge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// All four supported dock targets.
    pub const ALL: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];
}

/// Active drag state for repositioning the floating annotation bar.
/// Matches Apple Notes / PencilKit: clicking empty space without moving does
/// nothing (no flash, no drop zone, no cursor jump). Once dragged past
/// `BAR_DRAG_THRESHOLD` it lifts smoothly; past `BAR_COLLAPSE_THRESHOLD` it
/// collapses into a `42×42` active-tool orb, previews the target edge capsule,
/// and blooms open on release.
#[derive(Clone, Copy, Debug)]
pub struct BarDrag {
    /// Dock edge where the drag started (locks pre-collapse orientation).
    pub origin_dock: DockEdge,
    /// Center of the bar at pointer-down (stage-local coordinates).
    pub start_center: [f32; 2],
    /// Pointer offset from the bar center at pointer-down.
    pub grab_offset: [f32; 2],
    /// Current continuous anchor (pointer position while dragging, stage-local).
    pub current_anchor: [f32; 2],
    /// True only after pointer has actually moved past `BAR_DRAG_THRESHOLD`.
    pub started: bool,
    /// Whether the dragged pill has collapsed into the single active-tool orb.
    pub collapsed: bool,
    /// Smoothed pointer velocity in points/sec for effortless flick snapping.
    pub velocity: [f32; 2],
    /// Last pointer sample timestamp (seconds from `tx.clock()`).
    pub last_time: f64,
    /// Target dock edge highlighted by the translucent drop-zone capsule.
    pub snap_target: DockEdge,
}

/// Active annotation tool in the PDF reader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnnotTool {
    #[default]
    Select,
    Pen,
    Highlighter,
    Eraser,
}

/// Text markup variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkupKind {
    Highlight,
    Underline,
    StrikeOut,
}

impl MarkupKind {
    pub fn as_subtype(self) -> &'static [u8] {
        match self {
            Self::Highlight => b"Highlight",
            Self::Underline => b"Underline",
            Self::StrikeOut => b"StrikeOut",
        }
    }
}

/// Compact RGB color `[r, g, b]` in `0..=255` sRGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnotColor(pub [u8; 3]);

impl AnnotColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b])
    }

    pub fn to_pdf_rgb(self) -> [f32; 3] {
        [
            self.0[0] as f32 / 255.0,
            self.0[1] as f32 / 255.0,
            self.0[2] as f32 / 255.0,
        ]
    }

    pub fn from_pdf_rgb(rgb: [f32; 3]) -> Self {
        Self([
            (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        ])
    }

    pub fn to_rune(self, alpha: f32) -> rune::Color {
        rune::Color::srgba_u8(
            self.0[0],
            self.0[1],
            self.0[2],
            (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }
}

/// Chrome-inspired highlighter color palette.
pub const HIGHLIGHT_COLORS: &[(&str, AnnotColor)] = &[
    ("Yellow", AnnotColor::rgb(255, 235, 59)),
    ("Green", AnnotColor::rgb(105, 240, 130)),
    ("Blue", AnnotColor::rgb(100, 198, 255)),
    ("Pink", AnnotColor::rgb(255, 138, 184)),
    ("Orange", AnnotColor::rgb(255, 179, 71)),
];

/// Chrome-inspired pen color palette.
pub const PEN_COLORS: &[(&str, AnnotColor)] = &[
    ("Black", AnnotColor::rgb(24, 26, 32)),
    ("Blue", AnnotColor::rgb(26, 115, 232)),
    ("Red", AnnotColor::rgb(217, 48, 37)),
    ("Green", AnnotColor::rgb(24, 128, 56)),
    ("Purple", AnnotColor::rgb(132, 48, 206)),
    ("Orange", AnnotColor::rgb(232, 113, 10)),
];

/// Pen stroke width presets in upright PDF points.
pub const PEN_WIDTHS: &[(&str, f32)] = &[("Fine", 1.5), ("Medium", 3.0), ("Thick", 6.0)];

/// Highlighter brush width presets in upright PDF points.
pub const HIGHLIGHTER_WIDTHS: &[(&str, f32)] = &[("Narrow", 12.0), ("Medium", 18.0), ("Wide", 28.0)];

/// Compact normalized point in `[0..=1] × [0..=1]` upright page coordinates (8 bytes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

impl NormPoint {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn clamped(x: f32, y: f32) -> Self {
        Self {
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        }
    }

    pub fn dist_sq(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        dx * dx + dy * dy
    }
}

/// Convert normalized upright coordinates `(nx, ny)` to UI-rotated display coordinates.
#[inline]
pub fn norm_to_display(p: NormPoint, ui_rot: u8) -> NormPoint {
    match ui_rot % 4 {
        1 => NormPoint::new(1.0 - p.y, p.x),
        2 => NormPoint::new(1.0 - p.x, 1.0 - p.y),
        3 => NormPoint::new(p.y, 1.0 - p.x),
        _ => p,
    }
}

/// Convert UI-rotated display coordinates `(dx, dy)` back to normalized upright coordinates.
#[inline]
pub fn display_to_norm(p: NormPoint, ui_rot: u8) -> NormPoint {
    let q = match ui_rot % 4 {
        1 => NormPoint::new(p.y, 1.0 - p.x),
        2 => NormPoint::new(1.0 - p.x, 1.0 - p.y),
        3 => NormPoint::new(1.0 - p.y, p.x),
        _ => p,
    };
    NormPoint::clamped(q.x, q.y)
}

/// Rotate a normalized rect CW by `ui_rot` 90° steps (delegates to `pdf_text::rotate_rect_cw`).
#[inline]
pub fn norm_rect_to_display(r: PdfRect, ui_rot: u8) -> PdfRect {
    rotate_rect_cw(r, ui_rot)
}

/// PDF page geometry (visible CropBox/MediaBox and inherited `/Rotate` in `{0, 90, 180, 270}`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageBox {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    /// Inherited PDF `/Rotate` normalized to `{0, 90, 180, 270}` clockwise.
    pub rotate: i64,
}

impl PageBox {
    pub fn new(x0: f64, y0: f64, x1: f64, y1: f64, rotate: i64) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
            rotate: rotate.rem_euclid(360) / 90 * 90,
        }
    }

    pub fn raw_size(self) -> (f64, f64) {
        ((self.x1 - self.x0).max(1.0), (self.y1 - self.y0).max(1.0))
    }

    /// Visible upright width and height in PDF points after applying `/Rotate`.
    pub fn upright_size(self) -> (f64, f64) {
        let (w, h) = self.raw_size();
        if self.rotate == 90 || self.rotate == 270 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Map normalized upright page coords `[0..=1]` (top-left origin, +Y down)
    /// into PDF user space coordinates `(ux, uy)` (points, before `/Rotate`).
    #[inline]
    pub fn norm_to_pdf(self, p: NormPoint) -> [f64; 2] {
        let (w, h) = self.raw_size();
        let nx = p.x as f64;
        let ny = p.y as f64;
        match self.rotate {
            90 => [self.x0 + ny * w, self.y0 + nx * h],
            180 => [self.x1 - nx * w, self.y0 + ny * h],
            270 => [self.x1 - ny * w, self.y1 - nx * h],
            _ => [self.x0 + nx * w, self.y1 - ny * h],
        }
    }

    /// Map PDF user space coordinates `(ux, uy)` into normalized upright page coords `[0..=1]`.
    #[inline]
    pub fn pdf_to_norm(self, ux: f64, uy: f64) -> NormPoint {
        let (w, h) = self.raw_size();
        let (nx, ny) = match self.rotate {
            90 => ((uy - self.y0) / h, (ux - self.x0) / w),
            180 => ((self.x1 - ux) / w, (uy - self.y0) / h),
            270 => ((self.y1 - uy) / h, (self.x1 - ux) / w),
            _ => ((ux - self.x0) / w, (self.y1 - uy) / h),
        };
        NormPoint::clamped(nx as f32, ny as f32)
    }

    /// Convert a normalized upright rect into the 4 PDF-user-space QuadPoints corners
    /// in ISO 32000-1 order `[TL, TR, BL, BR]`.
    pub fn rect_to_pdf_quad(self, r: PdfRect) -> [f64; 8] {
        let tl = self.norm_to_pdf(NormPoint::new(r.x, r.y));
        let tr = self.norm_to_pdf(NormPoint::new(r.x + r.w, r.y));
        let bl = self.norm_to_pdf(NormPoint::new(r.x, r.y + r.h));
        let br = self.norm_to_pdf(NormPoint::new(r.x + r.w, r.y + r.h));
        [tl[0], tl[1], tr[0], tr[1], bl[0], bl[1], br[0], br[1]]
    }

    /// Convert 8 PDF QuadPoints numbers into a tight normalized upright `PdfRect`.
    pub fn pdf_quad_to_rect(self, q: &[f64; 8]) -> Option<PdfRect> {
        if q.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let pts = [
            self.pdf_to_norm(q[0], q[1]),
            self.pdf_to_norm(q[2], q[3]),
            self.pdf_to_norm(q[4], q[5]),
            self.pdf_to_norm(q[6], q[7]),
        ];
        let x0 = pts.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
        let y0 = pts.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let x1 = pts.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
        let y1 = pts.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        let r = PdfRect::clamped(x0, y0, x1, y1);
        (r.w > 0.0 || r.h > 0.0).then_some(r)
    }
}

/// Annotation geometry payload (compact in memory).
#[derive(Clone, Debug, PartialEq)]
pub enum AnnotKind {
    Markup {
        kind: MarkupKind,
        rects: Box<[PdfRect]>,
    },
    Ink {
        /// True when created as a translucent highlighter brush (Multiply blend).
        highlighter: bool,
        /// Stroke width in upright PDF points.
        width_pt: f32,
        /// Simplified polylines in normalized upright coordinates.
        strokes: Box<[Box<[NormPoint]>]>,
    },
}

/// A single annotation stored on a PDF page.
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: u64,
    /// Original PDF `/NM` string (e.g. `"filesmith-12"` or foreign reader id).
    pub nm: String,
    /// Original PDF object id if loaded from disk (so save/delete updates cleanly).
    pub source_obj: Option<ObjectId>,
    /// True when the unmodified annotation is already drawn in Poppler's base raster.
    /// Avoids double-darkening untouched loaded or just-saved annotations.
    pub in_base_raster: bool,
    pub color: AnnotColor,
    pub opacity: f32,
    pub kind: AnnotKind,
    /// Optional note text (`/Contents`).
    pub contents: Option<String>,
    /// Optional author/title (`/T`).
    pub author: Option<String>,
    /// Optional modification timestamp (`/M`, PDF date string `D:YYYYMMDDHHmmSSZ`).
    pub modified: Option<String>,
    /// Cached normalized upright axis-aligned bounding box for O(1) hit-test rejection.
    pub bbox: PdfRect,
}

impl Annotation {
    pub fn is_highlighter_layer(&self) -> bool {
        matches!(
            self.kind,
            AnnotKind::Markup {
                kind: MarkupKind::Highlight,
                ..
            } | AnnotKind::Ink {
                highlighter: true,
                ..
            }
        )
    }
}

pub fn compute_bbox(kind: &AnnotKind, upright_page_pt: (f32, f32)) -> PdfRect {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    match kind {
        AnnotKind::Markup { rects, .. } => {
            for r in rects.iter() {
                x0 = x0.min(r.x);
                y0 = y0.min(r.y);
                x1 = x1.max(r.x + r.w);
                y1 = y1.max(r.y + r.h);
            }
        }
        AnnotKind::Ink {
            strokes, width_pt, ..
        } => {
            for s in strokes.iter() {
                for p in s.iter() {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
            }
            if x0.is_finite() {
                let pad_x = (width_pt * 0.5) / upright_page_pt.0.max(1.0);
                let pad_y = (width_pt * 0.5) / upright_page_pt.1.max(1.0);
                x0 -= pad_x;
                y0 -= pad_y;
                x1 += pad_x;
                y1 += pad_y;
            }
        }
    }
    if !x0.is_finite() {
        return PdfRect::clamped(0.0, 0.0, 0.0, 0.0);
    }
    PdfRect::clamped(x0, y0, x1, y1)
}

#[inline]
pub fn point_to_segment_dist_sq(p: NormPoint, a: NormPoint, b: NormPoint) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-12 {
        return p.dist_sq(a);
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    let proj = NormPoint::new(a.x + t * abx, a.y + t * aby);
    p.dist_sq(proj)
}

#[inline]
fn rect_contains_expanded(r: PdfRect, p: NormPoint, tol_x: f32, tol_y: f32) -> bool {
    p.x >= r.x - tol_x && p.x <= r.x + r.w + tol_x && p.y >= r.y - tol_y && p.y <= r.y + r.h + tol_y
}

/// Fast hit-test against a single annotation in normalized upright coordinates.
/// Uses cached bounding box rejection before checking quads or segment distances.
pub fn hit_test_annot(
    a: &Annotation,
    p: NormPoint,
    tol_pt: f32,
    upright_page_pt: (f32, f32),
) -> bool {
    let tol_x = tol_pt / upright_page_pt.0.max(1.0);
    let tol_y = tol_pt / upright_page_pt.1.max(1.0);
    if !rect_contains_expanded(a.bbox, p, tol_x, tol_y) {
        return false;
    }
    match &a.kind {
        AnnotKind::Markup { rects, .. } => rects
            .iter()
            .any(|&r| rect_contains_expanded(r, p, tol_x, tol_y)),
        AnnotKind::Ink {
            strokes, width_pt, ..
        } => {
            // Convert distance check into isotropic point space so aspect ratio never skews eraser feel.
            let sx = upright_page_pt.0.max(1.0);
            let sy = upright_page_pt.1.max(1.0);
            let pp = NormPoint::new(p.x * sx, p.y * sy);
            let threshold = tol_pt + width_pt * 0.5;
            let threshold_sq = threshold * threshold;
            for stroke in strokes.iter() {
                if stroke.is_empty() {
                    continue;
                }
                if stroke.len() == 1 {
                    let a0 = NormPoint::new(stroke[0].x * sx, stroke[0].y * sy);
                    if pp.dist_sq(a0) <= threshold_sq {
                        return true;
                    }
                    continue;
                }
                for pair in stroke.windows(2) {
                    let a0 = NormPoint::new(pair[0].x * sx, pair[0].y * sy);
                    let b0 = NormPoint::new(pair[1].x * sx, pair[1].y * sy);
                    if point_to_segment_dist_sq(pp, a0, b0) <= threshold_sq {
                        return true;
                    }
                }
            }
            false
        }
    }
}

/// Find the topmost annotation on a page intersecting normalized point `p`.
pub fn pick_annotation(
    annots: &[Annotation],
    p: NormPoint,
    tol_pt: f32,
    upright_page_pt: (f32, f32),
) -> Option<usize> {
    annots
        .iter()
        .rposition(|a| hit_test_annot(a, p, tol_pt, upright_page_pt))
}

/// Find ALL annotation ids intersecting the swept segment `a -> b` (topmost first) so fast
/// eraser swipes never jump over thin pen strokes between pointer samples.
pub fn pick_annotations_along_segment(
    annots: &[Annotation],
    a: NormPoint,
    b: NormPoint,
    tol_pt: f32,
    upright_page_pt: (f32, f32),
) -> Vec<u64> {
    let sx = upright_page_pt.0.max(1.0);
    let sy = upright_page_pt.1.max(1.0);
    let dist_pt = ((b.x - a.x) * sx).hypot((b.y - a.y) * sy);
    let step_pt = (tol_pt * 0.65).max(3.0);
    let steps = ((dist_pt / step_pt).ceil() as usize).clamp(1, 24);
    let mut hits = Vec::new();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let p = NormPoint::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        if let Some(idx) = pick_annotation(annots, p, tol_pt, upright_page_pt) {
            let id = annots[idx].id;
            if !hits.contains(&id) {
                hits.push(id);
            }
        }
    }
    hits
}

/// Iterative Ramer-Douglas-Peucker polyline simplification.
/// Safe on arbitrarily long strokes (no recursion stack overflow risk).
pub fn simplify_rdp(points: &[NormPoint], epsilon: f32) -> Box<[NormPoint]> {
    if points.len() <= 2 || epsilon <= 0.0 {
        return points.to_vec().into_boxed_slice();
    }
    let eps_sq = epsilon * epsilon;
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = Vec::with_capacity(64);
    stack.push((0usize, points.len() - 1));
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = points[start];
        let b = points[end];
        let mut max_d_sq = -1.0_f32;
        let mut split = start;
        for (i, &pt) in points.iter().enumerate().take(end).skip(start + 1) {
            let d_sq = point_to_segment_dist_sq(pt, a, b);
            if d_sq > max_d_sq {
                max_d_sq = d_sq;
                split = i;
            }
        }
        if max_d_sq > eps_sq {
            keep[split] = true;
            stack.push((start, split));
            stack.push((split, end));
        }
    }
    points
        .iter()
        .enumerate()
        .filter_map(|(i, &pt)| keep[i].then_some(pt))
        .collect::<Vec<_>>()
        .into_boxed_slice()
}

/// Merge adjacent/overlapping text highlight rects on the same line into clean quads.
pub fn merge_line_rects(rects: &[PdfRect]) -> Box<[PdfRect]> {
    if rects.len() <= 1 {
        return rects.to_vec().into_boxed_slice();
    }
    let mut sorted = rects.to_vec();
    sorted.sort_by(|a, b| {
        a.y.total_cmp(&b.y)
            .then_with(|| a.x.total_cmp(&b.x))
    });
    let mut out: Vec<PdfRect> = Vec::with_capacity(sorted.len());
    for r in sorted {
        if r.w <= 0.0 || r.h <= 0.0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let y_overlap = (last.y + last.h).min(r.y + r.h) - last.y.max(r.y);
            let min_h = last.h.min(r.h).max(0.001);
            let close_x = r.x <= last.x + last.w + 0.006 && r.x + r.w >= last.x - 0.006;
            if y_overlap > min_h * 0.45 && close_x {
                let x0 = last.x.min(r.x);
                let y0 = last.y.min(r.y);
                let x1 = (last.x + last.w).max(r.x + r.w);
                let y1 = (last.y + last.h).max(r.y + r.h);
                *last = PdfRect::clamped(x0, y0, x1, y1);
                continue;
            }
        }
        out.push(r);
    }
    out.into_boxed_slice()
}

/// Reversible command stored in the undo/redo history.
#[derive(Clone, Debug)]
pub enum UndoAction {
    Add {
        page_slot: usize,
        annot: Annotation,
    },
    Remove {
        page_slot: usize,
        index: usize,
        annot: Annotation,
    },
    Update {
        page_slot: usize,
        before: Annotation,
        after: Annotation,
    },
    Batch(Vec<UndoAction>),
}

/// Pending text selection ready to be highlighted/underlined/struck out.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingSelection {
    pub page_slot: usize,
    pub page_idx: usize,
    pub rects: Box<[PdfRect]>,
    pub text_preview: String,
}

/// In-progress freehand stroke rasterized incrementally at display refresh rate.
pub struct LiveStroke {
    pub page_slot: usize,
    pub ui_rot: u8,
    pub highlighter: bool,
    pub color: AnnotColor,
    pub opacity: f32,
    pub width_pt: f32,
    pub upright_page_pt: (f32, f32),
    /// Raw (distance-filtered) points in normalized upright page coords.
    pub points: Vec<NormPoint>,
    /// Last committed midpoint of the quadratic Bezier smoothing spline.
    pub last_mid: NormPoint,
    /// Incremental RGBA bitmap buffer (straight alpha).
    pub rgba: Vec<u8>,
    /// Per-pixel coverage buffer for highlighter strokes (prevents dark joint overlapping).
    pub coverage: Vec<u8>,
    pub size: (u32, u32),
    pub px: Pixels,
    /// Bounding pixel rect currently painted into `rgba` (for fast partial clear/redraw).
    pub last_dirty: Option<[u32; 4]>,
    /// Hold-to-snap recognition, morph animation, and live reshape state.
    pub shape: Option<shape::ShapeLiveState>,
}

/// Per-document annotation state attached to `Doc`.
pub struct PdfAnnotState {
    pub toolbar_open: bool,
    pub bar_dock: DockEdge,
    pub bar_drag: Option<BarDrag>,
    pub tool: AnnotTool,
    pub highlight_color: AnnotColor,
    pub pen_color: AnnotColor,
    pub pen_width_pt: f32,
    pub highlighter_width_pt: f32,
    pub dirty: bool,
    /// Loaded from PDF on background task?
    pub loaded: bool,
    pub loading: bool,
    /// Per-page annotations indexed by `orig_n - 1` (`page_slot`).
    pub pages: BTreeMap<usize, Vec<Annotation>>,
    pub links: BTreeMap<u32, Vec<crate::pdf::links::Link>>,
    /// Original PDF objects removed/modified so saving removes them cleanly.
    pub deleted_source_objs: HashSet<ObjectId>,
    /// Page slots (`orig_n - 1`) whose base raster must be refreshed after a save or clean-base rebuild.
    pub dirty_base_pages: HashSet<usize>,
    /// Clean-base temp PDF used by Poppler when an `in_base_raster` annotation was edited/erased.
    pub clean_base_path: Option<PathBuf>,
    pub clean_base_gen: u64,
    pub clean_base_dirty: bool,
    /// Currently selected annotation `(page_slot, annot_id)` for recolor/delete.
    pub selected: Option<(usize, u64)>,
    /// Pending text selection from `on_selection_change` for the quick-picker bar.
    pub pending_selection: Option<PendingSelection>,
    /// Active drag-erase batch (grouped into a single Undo entry on pointer up).
    pub erase_batch: Vec<UndoAction>,
    /// Previous eraser point `(page_slot, norm)` for segment-swept hit testing.
    pub erase_last_pt: Option<(usize, NormPoint)>,
    /// Active drag-erase already-hit page guard & stroke state.
    pub live_stroke: Option<LiveStroke>,
    /// Undo & redo stacks.
    pub undo: Vec<UndoAction>,
    pub redo: Vec<UndoAction>,
    next_id: u64,
}

impl Default for PdfAnnotState {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfAnnotState {
    pub fn new() -> Self {
        Self {
            toolbar_open: false,
            bar_dock: DockEdge::Top,
            bar_drag: None,
            tool: AnnotTool::Select,
            highlight_color: HIGHLIGHT_COLORS[0].1,
            pen_color: PEN_COLORS[1].1,
            pen_width_pt: PEN_WIDTHS[1].1,
            highlighter_width_pt: HIGHLIGHTER_WIDTHS[1].1,
            dirty: false,
            loaded: false,
            loading: false,
            pages: BTreeMap::new(),
            links: BTreeMap::new(),
            deleted_source_objs: HashSet::new(),
            dirty_base_pages: HashSet::new(),
            clean_base_path: None,
            clean_base_gen: 0,
            clean_base_dirty: false,
            selected: None,
            pending_selection: None,
            erase_batch: Vec::new(),
            erase_last_pt: None,
            live_stroke: None,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    #[cfg(test)]
    pub fn total_count(&self) -> usize {
        self.pages.values().map(Vec::len).sum()
    }

    pub fn page_annots(&self, page_slot: usize) -> &[Annotation] {
        self.pages.get(&page_slot).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn selected_annot(&self) -> Option<(usize, &Annotation)> {
        let (slot, id) = self.selected?;
        let a = self.page_annots(slot).iter().find(|a| a.id == id)?;
        Some((slot, a))
    }

    /// Push an undo action (clearing redo and enforcing `MAX_UNDO_STEPS`).
    pub fn push_undo(&mut self, action: UndoAction) {
        self.redo.clear();
        self.undo.push(action);
        if self.undo.len() > MAX_UNDO_STEPS {
            let overflow = self.undo.len() - MAX_UNDO_STEPS;
            self.undo.drain(..overflow);
        }
    }

    /// Add a new annotation and record it in undo history.
    pub fn add_annotation(
        &mut self,
        page_slot: usize,
        color: AnnotColor,
        opacity: f32,
        kind: AnnotKind,
        upright_page_pt: (f32, f32),
    ) -> u64 {
        let id = self.alloc_id();
        let bbox = compute_bbox(&kind, upright_page_pt);
        let annot = Annotation {
            id,
            nm: format!("filesmith-{id}"),
            source_obj: None,
            in_base_raster: false,
            color,
            opacity,
            kind,
            contents: None,
            author: None,
            modified: Some(pdf_io::now_pdf_date()),
            bbox,
        };
        self.pages
            .entry(page_slot)
            .or_default()
            .push(annot.clone());
        self.dirty = true;
        self.push_undo(UndoAction::Add { page_slot, annot });
        id
    }

    /// Remove an annotation by id. Returns the removed annotation and records undo (or appends
    /// to `erase_batch` when `batch` is true).
    pub fn remove_by_id(&mut self, page_slot: usize, id: u64, batch: bool) -> Option<Annotation> {
        let list = self.pages.get_mut(&page_slot)?;
        let index = list.iter().position(|a| a.id == id)?;
        let annot = list.remove(index);
        if list.is_empty() {
            self.pages.remove(&page_slot);
        }
        if annot.in_base_raster
            && let Some(obj) = annot.source_obj
        {
            self.deleted_source_objs.insert(obj);
            self.dirty_base_pages.insert(page_slot);
            self.clean_base_dirty = true;
        }
        if self.selected == Some((page_slot, id)) {
            self.selected = None;
        }
        self.dirty = true;
        let action = UndoAction::Remove {
            page_slot,
            index,
            annot: annot.clone(),
        };
        if batch {
            self.erase_batch.push(action);
        } else {
            self.push_undo(action);
        }
        Some(annot)
    }

    /// Flush accumulated drag-erase removals as a single undoable batch.
    pub fn commit_erase_batch(&mut self) {
        if self.erase_batch.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.erase_batch);
        if batch.len() == 1 {
            self.push_undo(batch.into_iter().next().unwrap());
        } else {
            self.push_undo(UndoAction::Batch(batch));
        }
    }

    /// Change color of an existing annotation (and optionally markup kind).
    pub fn update_annotation(
        &mut self,
        page_slot: usize,
        id: u64,
        new_color: AnnotColor,
        new_markup_kind: Option<MarkupKind>,
    ) -> bool {
        let mut need_clean = None;
        let updated = {
            let Some(list) = self.pages.get_mut(&page_slot) else {
                return false;
            };
            let Some(a) = list.iter_mut().find(|a| a.id == id) else {
                return false;
            };
            let before = a.clone();
            let mut changed = false;
            if a.color != new_color {
                a.color = new_color;
                changed = true;
            }
            if let (Some(mk), AnnotKind::Markup { kind, .. }) = (new_markup_kind, &mut a.kind)
                && *kind != mk
            {
                *kind = mk;
                a.opacity = if mk == MarkupKind::Highlight {
                    HIGHLIGHT_OPACITY
                } else {
                    1.0
                };
                changed = true;
            }
            if !changed {
                return false;
            }
            if a.in_base_raster {
                if let Some(obj) = a.source_obj {
                    need_clean = Some(obj);
                }
                a.in_base_raster = false;
            }
            a.modified = Some(pdf_io::now_pdf_date());
            (before, a.clone())
        };
        if let Some(obj) = need_clean {
            self.deleted_source_objs.insert(obj);
            self.dirty_base_pages.insert(page_slot);
            self.clean_base_dirty = true;
        }
        self.dirty = true;
        self.push_undo(UndoAction::Update {
            page_slot,
            before: updated.0,
            after: updated.1,
        });
        true
    }

    fn apply_action(&mut self, action: &UndoAction, undo: bool) {
        match action {
            UndoAction::Add { page_slot, annot } => {
                if undo {
                    if let Some(list) = self.pages.get_mut(page_slot) {
                        list.retain(|a| a.id != annot.id);
                        if list.is_empty() {
                            self.pages.remove(page_slot);
                        }
                    }
                    if self.selected == Some((*page_slot, annot.id)) {
                        self.selected = None;
                    }
                } else {
                    self.pages
                        .entry(*page_slot)
                        .or_default()
                        .push(annot.clone());
                }
            }
            UndoAction::Remove {
                page_slot,
                index,
                annot,
            } => {
                if undo {
                    let list = self.pages.entry(*page_slot).or_default();
                    let idx = (*index).min(list.len());
                    let mut restored = annot.clone();
                    if restored.in_base_raster
                        && let Some(obj) = restored.source_obj
                    {
                        self.deleted_source_objs.remove(&obj);
                        self.dirty_base_pages.insert(*page_slot);
                        self.clean_base_dirty = true;
                        restored.in_base_raster = true;
                    }
                    list.insert(idx, restored);
                } else {
                    if let Some(list) = self.pages.get_mut(page_slot) {
                        list.retain(|a| a.id != annot.id);
                        if list.is_empty() {
                            self.pages.remove(page_slot);
                        }
                    }
                    if annot.in_base_raster
                        && let Some(obj) = annot.source_obj
                    {
                        self.deleted_source_objs.insert(obj);
                        self.dirty_base_pages.insert(*page_slot);
                        self.clean_base_dirty = true;
                    }
                    if self.selected == Some((*page_slot, annot.id)) {
                        self.selected = None;
                    }
                }
            }
            UndoAction::Update {
                page_slot,
                before,
                after,
            } => {
                let target = if undo { before } else { after };
                if let Some(list) = self.pages.get_mut(page_slot)
                    && let Some(a) = list.iter_mut().find(|a| a.id == target.id)
                {
                    *a = target.clone();
                }
                if undo && before.in_base_raster
                    && let Some(obj) = before.source_obj
                {
                    self.deleted_source_objs.remove(&obj);
                    self.dirty_base_pages.insert(*page_slot);
                    self.clean_base_dirty = true;
                } else if !undo && before.in_base_raster
                    && let Some(obj) = before.source_obj
                {
                    self.deleted_source_objs.insert(obj);
                    self.dirty_base_pages.insert(*page_slot);
                    self.clean_base_dirty = true;
                }
            }
            UndoAction::Batch(items) => {
                if undo {
                    for item in items.iter().rev() {
                        self.apply_action(item, true);
                    }
                } else {
                    for item in items {
                        self.apply_action(item, false);
                    }
                }
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(action) = self.undo.pop() else {
            return false;
        };
        self.apply_action(&action, true);
        self.redo.push(action);
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(action) = self.redo.pop() else {
            return false;
        };
        self.apply_action(&action, false);
        self.undo.push(action);
        self.dirty = true;
        true
    }

    /// Install annotations loaded from disk (does not mark document dirty).
    pub fn set_loaded(&mut self, pages: BTreeMap<usize, Vec<Annotation>>) {
        let mut max_id = self.next_id;
        for list in pages.values() {
            for a in list {
                max_id = max_id.max(a.id + 1);
            }
        }
        // Only merge loaded annotations if the user hasn't already added edits before load finished.
        if self.pages.is_empty() && !self.dirty {
            self.pages = pages;
            self.next_id = max_id;
        } else {
            for (slot, mut list) in pages {
                for a in &mut list {
                    a.id = max_id;
                    max_id += 1;
                }
                let entry = self.pages.entry(slot).or_default();
                let mut combined = list;
                combined.append(entry);
                *entry = combined;
            }
            self.next_id = max_id;
        }
        self.loaded = true;
        self.loading = false;
    }

    /// Mark all current annotations as baked into the freshly saved PDF base raster,
    /// recording the written PDF `ObjectId`s so subsequent edits/deletes stay exact.
    pub fn mark_saved(&mut self, written: &std::collections::HashMap<u64, ObjectId>) {
        self.dirty = false;
        self.deleted_source_objs.clear();
        self.dirty_base_pages.clear();
        self.drop_clean_base();
        self.clean_base_dirty = false;
        for list in self.pages.values_mut() {
            for a in list {
                if let Some(&oid) = written.get(&a.id) {
                    a.source_obj = Some(oid);
                }
                a.in_base_raster = true;
            }
        }
    }

    /// Compute the lightweight working bitmap dimensions for an active `LiveStroke`.
    pub fn live_stroke_size(pw: f32, ph: f32, scale: f32) -> (u32, u32) {
        let s = scale.clamp(1.0, 2.0) as f64;
        let mut w = (pw.max(1.0) as f64) * s;
        let mut h = (ph.max(1.0) as f64) * s;
        let pixels = w * h;
        if pixels > MAX_LIVE_PIXELS {
            let k = (MAX_LIVE_PIXELS / pixels).sqrt();
            w *= k;
            h *= k;
        }
        let max_dim = w.max(h);
        if max_dim > MAX_LIVE_EDGE {
            let k = MAX_LIVE_EDGE / max_dim;
            w *= k;
            h *= k;
        }
        (w.round().clamp(64.0, MAX_LIVE_EDGE) as u32, h.round().clamp(64.0, MAX_LIVE_EDGE) as u32)
    }

    /// Discard transient editing state when leaving a tab.
    pub fn release_caches(&mut self) {
        self.live_stroke = None;
        self.erase_last_pt = None;
        self.bar_drag = None;
    }

    /// Remove any temp clean-base file when closing a document.
    pub fn drop_clean_base(&mut self) {
        if let Some(path) = self.clean_base_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for PdfAnnotState {
    fn drop(&mut self) {
        self.drop_clean_base();
    }
}
