//! Anti-aliased masks for committed ink and incremental live-stroke drawing.

use super::{
    AnnotColor, LiveStroke, NormPoint, norm_rect_to_display,
    norm_to_display, point_to_segment_dist_sq,
};
use crate::pdf_text::PdfRect;
use rune::Pixels;

/// Premultiplied-correct straight-alpha source-over blend of `color` with `alpha` onto `dst`.
#[inline]
fn blend_over(dst: &mut [u8; 4], rgb: [u8; 3], src_a: f32) {
    if src_a <= 0.001 {
        return;
    }
    let sa = src_a.clamp(0.0, 1.0);
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-5 {
        return;
    }
    let inv_sa = 1.0 - sa;
    let inv_out = 1.0 / out_a;
    for c in 0..3 {
        let sc = rgb[c] as f32 / 255.0;
        let dc = dst[c] as f32 / 255.0;
        let out_c = (sc * sa + dc * da * inv_sa) * inv_out;
        dst[c] = (out_c.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
}

/// Fill an axis-aligned rectangle in display pixel coordinates.
fn fill_rect(buf: &mut [u8], w: u32, h: u32, r: PdfRect, rgb: [u8; 3], alpha: f32) {
    let wf = w as f32;
    let hf = h as f32;
    let x0 = (r.x * wf).floor().max(0.0) as u32;
    let y0 = (r.y * hf).floor().max(0.0) as u32;
    let x1 = ((r.x + r.w) * wf).ceil().min(wf) as u32;
    let y1 = ((r.y + r.h) * hf).ceil().min(hf) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let stride = w as usize;
    for y in y0..y1 {
        let row = (y as usize) * stride;
        for x in x0..x1 {
            let idx = (row + x as usize) * 4;
            let px: &mut [u8; 4] = (&mut buf[idx..idx + 4]).try_into().unwrap();
            blend_over(px, rgb, alpha);
        }
    }
}

/// Draw an anti-aliased round-capped capsule segment in pixel space.
/// When `coverage` is `Some`, uses max-coverage compositing so overlapping segments inside a
/// single stroke have uniform opacity (no dark beads at bends/joints).
/// Returns the dirty pixel rect `[x, y, width, height]` touched by the segment.
fn draw_capsule_px(
    buf: &mut [u8],
    mut coverage: Option<&mut [u8]>,
    w: u32,
    h: u32,
    a_px: NormPoint,
    b_px: NormPoint,
    radius_px: f32,
    rgb: [u8; 3],
    opacity: f32,
) -> Option<[u32; 4]> {
    let r = radius_px.max(0.5);
    let aa = 1.0_f32;
    let pad = r + aa;
    let x0 = (a_px.x.min(b_px.x) - pad).floor().max(0.0) as u32;
    let y0 = (a_px.y.min(b_px.y) - pad).floor().max(0.0) as u32;
    let x1 = (a_px.x.max(b_px.x) + pad).ceil().min(w as f32) as u32;
    let y1 = (a_px.y.max(b_px.y) + pad).ceil().min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let outer = r + 0.5;
    let outer_sq = outer * outer;
    let inner = (r - 0.5).max(0.0);
    let inner_sq = inner * inner;
    let stride = w as usize;
    let mut dirty = false;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = (y as usize) * stride;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let d_sq = point_to_segment_dist_sq(NormPoint::new(px, py), a_px, b_px);
            if d_sq > outer_sq {
                continue;
            }
            let cov = if d_sq <= inner_sq {
                1.0
            } else {
                (outer - d_sq.sqrt()).clamp(0.0, 1.0)
            };
            if cov <= 0.004 {
                continue;
            }
            let p_idx = row + x as usize;
            let idx = p_idx * 4;
            if let Some(cov_buf) = coverage.as_deref_mut() {
                let cov_u8 = (cov * 255.0).round() as u8;
                if cov_u8 <= cov_buf[p_idx] {
                    continue;
                }
                cov_buf[p_idx] = cov_u8;
                let alpha = (cov_u8 as f32 / 255.0) * opacity;
                buf[idx] = rgb[0];
                buf[idx + 1] = rgb[1];
                buf[idx + 2] = rgb[2];
                buf[idx + 3] = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
            } else {
                let pixel: &mut [u8; 4] = (&mut buf[idx..idx + 4]).try_into().unwrap();
                blend_over(pixel, rgb, cov * opacity);
            }
            dirty = true;
        }
    }
    dirty.then_some([x0, y0, x1 - x0, y1 - y0])
}

#[inline]
fn midpoint(a: NormPoint, b: NormPoint) -> NormPoint {
    NormPoint::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
}

#[inline]
fn eval_quad(p0: NormPoint, ctrl: NormPoint, p1: NormPoint, t: f32) -> NormPoint {
    let u = 1.0 - t;
    NormPoint::new(
        u * u * p0.x + 2.0 * u * t * ctrl.x + t * t * p1.x,
        u * u * p0.y + 2.0 * u * t * ctrl.y + t * t * p1.y,
    )
}

/// Union two `[x, y, w, h]` pixel rectangles.
#[inline]
fn union_rect(a: Option<[u32; 4]>, b: Option<[u32; 4]>) -> Option<[u32; 4]> {
    match (a, b) {
        (Some(ra), Some(rb)) => {
            let x0 = ra[0].min(rb[0]);
            let y0 = ra[1].min(rb[1]);
            let x1 = (ra[0] + ra[2]).max(rb[0] + rb[2]);
            let y1 = (ra[1] + ra[3]).max(rb[1] + rb[3]);
            Some([x0, y0, x1 - x0, y1 - y0])
        }
        (Some(ra), None) => Some(ra),
        (None, rb) => rb,
    }
}

/// Tessellate a quadratic Bezier segment in pixel space into short smooth chords.
fn for_each_quad_chord(
    p0: NormPoint,
    ctrl: NormPoint,
    p1: NormPoint,
    mut f: impl FnMut(NormPoint, NormPoint),
) {
    let approx_len = p0.dist_sq(ctrl).sqrt() + ctrl.dist_sq(p1).sqrt();
    let steps = ((approx_len / 3.5).ceil() as usize).clamp(1, 24);
    let mut prev = p0;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let next = if i == steps {
            p1
        } else {
            eval_quad(p0, ctrl, p1, t)
        };
        f(prev, next);
        prev = next;
    }
}

/// Walk a stroke in pixel space:
/// - Sharp-cornered geometric shapes (triangles, rectangles, squares, diamonds, quads,
///   polygons, sharp V-barbs) keep razor-sharp straight segments.
/// - Freehand ink and smooth high-resolution curves (ellipses/circles) use the silky
///   midpoint quadratic Bezier spline matching `pdf_io::build_appearance_stream` and
///   `LiveStroke`.
fn for_each_smooth_segment(
    points: &[NormPoint],
    page_pt: (f32, f32),
    to_px: impl Fn(NormPoint) -> NormPoint,
    mut f: impl FnMut(NormPoint, NormPoint),
) {
    match points.len() {
        0 => {}
        1 => {
            let p = to_px(points[0]);
            f(p, p);
        }
        2 => {
            f(to_px(points[0]), to_px(points[1]));
        }
        _ if super::shape::is_sharp_polyline(points, page_pt) => {
            for w in points.windows(2) {
                f(to_px(w[0]), to_px(w[1]));
            }
        }
        _ => {
            let mut prev_mid = to_px(midpoint(points[0], points[1]));
            f(to_px(points[0]), prev_mid);
            for i in 1..(points.len() - 1) {
                let ctrl = to_px(points[i]);
                let next_mid = to_px(midpoint(points[i], points[i + 1]));
                for_each_quad_chord(prev_mid, ctrl, next_mid, &mut f);
                prev_mid = next_mid;
            }
            f(prev_mid, to_px(points[points.len() - 1]));
        }
    }
}

/// Draw a subtle anti-aliased expanding snap confirmation ring in pixel space.
fn draw_pulse_ring(
    buf: &mut [u8],
    w: u32,
    h: u32,
    center: NormPoint,
    radius_px: f32,
    thickness_px: f32,
    rgb: [u8; 3],
    alpha: f32,
) -> Option<[u32; 4]> {
    if alpha <= 0.004 || radius_px <= 0.5 {
        return None;
    }
    let half_t = (thickness_px * 0.5).max(0.75);
    let outer = radius_px + half_t + 1.0;
    let inner = (radius_px - half_t - 1.0).max(0.0);
    let x0 = (center.x - outer).floor().max(0.0) as u32;
    let y0 = (center.y - outer).floor().max(0.0) as u32;
    let x1 = (center.x + outer).ceil().min(w as f32) as u32;
    let y1 = (center.y + outer).ceil().min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let stride = w as usize;
    let mut dirty = false;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let dy = py - center.y;
        let row = (y as usize) * stride;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let dx = px - center.x;
            let dist = dx.hypot(dy);
            if dist > outer || dist < inner {
                continue;
            }
            let edge = (half_t + 0.5 - (dist - radius_px).abs()).clamp(0.0, 1.0);
            if edge <= 0.01 {
                continue;
            }
            let idx = (row + x as usize) * 4;
            let pixel: &mut [u8; 4] = (&mut buf[idx..idx + 4]).try_into().unwrap();
            blend_over(pixel, rgb, edge * alpha);
            dirty = true;
        }
    }
    dirty.then_some([x0, y0, x1 - x0, y1 - y0])
}

/// Clear only a pixel rectangle `[x, y, rw, rh]` inside an RGBA buffer (and optional coverage buffer).
fn clear_rect_px(rgba: &mut [u8], mut cov: Option<&mut [u8]>, w: u32, h: u32, rect: [u32; 4]) {
    let x0 = rect[0].min(w);
    let y0 = rect[1].min(h);
    let x1 = rect[0].saturating_add(rect[2]).min(w);
    let y1 = rect[1].saturating_add(rect[3]).min(h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let stride = w as usize;
    let row_px = (x1 - x0) as usize;
    for y in y0..y1 {
        let p0 = (y as usize) * stride + x0 as usize;
        rgba[p0 * 4..(p0 + row_px) * 4].fill(0);
        if let Some(c) = cov.as_deref_mut() {
            c[p0..p0 + row_px].fill(0);
        }
    }
}

fn deposit_coverage_capsule(cov_buf: &mut [u8], w: u32, h: u32, a: NormPoint, b: NormPoint, r: f32) {
    let r = r.max(0.5);
    let pad = r + 1.0;
    let x0 = (a.x.min(b.x) - pad).floor().max(0.0) as u32;
    let y0 = (a.y.min(b.y) - pad).floor().max(0.0) as u32;
    let x1 = (a.x.max(b.x) + pad).ceil().min(w as f32) as u32;
    let y1 = (a.y.max(b.y) + pad).ceil().min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let outer = r + 0.5;
    let outer_sq = outer * outer;
    let inner = (r - 0.5).max(0.0);
    let inner_sq = inner * inner;
    let stride = w as usize;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = (y as usize) * stride;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let d_sq = point_to_segment_dist_sq(NormPoint::new(px, py), a, b);
            if d_sq > outer_sq {
                continue;
            }
            let u = if d_sq <= inner_sq {
                255u8
            } else {
                ((outer - d_sq.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8
            };
            let slot = &mut cov_buf[row + x as usize];
            if u > *slot {
                *slot = u;
            }
        }
    }
}

/// Build a crisp 2x HiDPI circular eraser cursor RGBA buffer with a centered hotspot.
/// Dark outer halo + crisp white ring + subtle center dot so it reads clearly on light & dark PDFs.
pub fn build_eraser_cursor(diameter_pt: f32) -> (u32, u32, Vec<u8>, [u32; 2]) {
    let scale = 2.0_f32;
    let d_px = (diameter_pt * scale).round().clamp(28.0, 72.0);
    let side = (d_px as u32 + 8).min(96);
    let center = side as f32 * 0.5;
    let r = d_px * 0.5;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    for y in 0..side {
        for x in 0..side {
            let dx = (x as f32 + 0.5) - center;
            let dy = (y as f32 + 0.5) - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * side + x) * 4) as usize;
            let px: &mut [u8; 4] = (&mut rgba[idx..idx + 4]).try_into().unwrap();
            // Soft translucent interior fill so the user feels the eraser footprint.
            if dist < r - 1.5 {
                blend_over(px, [255, 255, 255], 0.22);
            }
            // Crisp white inner ring (1.5 px wide).
            let white_a = (1.0 - (dist - (r - 1.2)).abs() / 1.4).clamp(0.0, 1.0);
            if white_a > 0.01 {
                blend_over(px, [255, 255, 255], white_a * 0.95);
            }
            // High-contrast dark outer ring (1.5 px wide).
            let dark_a = (1.0 - (dist - (r + 0.8)).abs() / 1.3).clamp(0.0, 1.0);
            if dark_a > 0.01 {
                blend_over(px, [20, 24, 34], dark_a * 0.85);
            }
            // Tiny center dot for pinpoint hit feedback.
            if dist <= 2.6 {
                let dot_a = (2.6 - dist).clamp(0.0, 1.0);
                blend_over(px, [20, 24, 34], dot_a * 0.78);
            }
        }
    }
    let hot = (side / 2).min(side - 1);
    (side, side, rgba, [hot, hot])
}

/// Build a crisp 2x HiDPI pen/highlighter nib cursor tinted to the active ink color.
pub fn build_nib_cursor(rgb: [u8; 3], diameter_pt: f32, highlighter: bool) -> (u32, u32, Vec<u8>, [u32; 2]) {
    let scale = 2.0_f32;
    let d_px = (diameter_pt * scale).round().clamp(12.0, 64.0);
    let side = (d_px as u32 + 10).min(88);
    let center = side as f32 * 0.5;
    let r = (d_px * 0.5).max(4.0);
    let fill_alpha = if highlighter { 0.48 } else { 0.92 };
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    for y in 0..side {
        for x in 0..side {
            let dx = (x as f32 + 0.5) - center;
            let dy = (y as f32 + 0.5) - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = ((y * side + x) * 4) as usize;
            let px: &mut [u8; 4] = (&mut rgba[idx..idx + 4]).try_into().unwrap();
            if dist <= r + 0.5 {
                let a = (r + 0.5 - dist).clamp(0.0, 1.0) * fill_alpha;
                blend_over(px, rgb, a);
            }
            let white_a = (1.0 - (dist - (r + 0.6)).abs() / 1.2).clamp(0.0, 1.0);
            if white_a > 0.01 {
                blend_over(px, [255, 255, 255], white_a * 0.92);
            }
            let dark_a = (1.0 - (dist - (r + 2.0)).abs() / 1.2).clamp(0.0, 1.0);
            if dark_a > 0.01 {
                blend_over(px, [20, 24, 34], dark_a * 0.72);
            }
        }
    }
    let hot = (side / 2).min(side - 1);
    (side, side, rgba, [hot, hot])
}

/// Maximum single-stroke mask edge in pixels (keeps giant scribbles bounded while normal
/// strokes stay razor-sharp even at high zoom).
const MAX_STROKE_MASK_EDGE: f32 = 2048.0;

/// Rasterize a single `Ink` annotation into a tight-bbox **white-alpha** RGBA mask
/// (`rgb = [255, 255, 255]`, straight `alpha = max-coverage`).
/// Mounted with `el().pixels_tint(color)` so recoloring is O(1) GPU-side and erasing
/// removes one lightweight element with zero full-page re-rasterization.
/// Returns `(display_norm_rect, width_px, height_px, rgba, capped)`.
pub fn raster_ink_mask(
    strokes: &[Box<[NormPoint]>],
    width_pt: f32,
    ui_rot: u8,
    pw: f32,
    ph: f32,
    scale: f32,
    upright_page_pt: (f32, f32),
) -> Option<(PdfRect, u32, u32, Vec<u8>, bool)> {
    let wf = pw.max(1.0);
    let hf = ph.max(1.0);
    let s = scale.clamp(1.0, 2.5);
    let mut bx0 = f32::INFINITY;
    let mut by0 = f32::INFINITY;
    let mut bx1 = f32::NEG_INFINITY;
    let mut by1 = f32::NEG_INFINITY;
    for st in strokes {
        for &p in st.iter() {
            let d = norm_to_display(p, ui_rot);
            bx0 = bx0.min(d.x * wf);
            by0 = by0.min(d.y * hf);
            bx1 = bx1.max(d.x * wf);
            by1 = by1.max(d.y * hf);
        }
    }
    if !bx0.is_finite() {
        return None;
    }
    let pt_denom = if ui_rot % 2 == 1 {
        upright_page_pt.1
    } else {
        upright_page_pt.0
    }
    .max(1.0);
    let disp_px_per_pt = wf / pt_denom;
    let radius_pt_disp = (width_pt * 0.5 * disp_px_per_pt).max(0.5);
    let pad = radius_pt_disp + 2.0;
    let dx0 = (bx0 - pad).max(0.0);
    let dy0 = (by0 - pad).max(0.0);
    let dx1 = (bx1 + pad).min(wf);
    let dy1 = (by1 + pad).min(hf);
    let disp_w = (dx1 - dx0).max(1.0);
    let disp_h = (dy1 - dy0).max(1.0);
    let mut mask_scale = s;
    let mut capped = false;
    if disp_w * mask_scale > MAX_STROKE_MASK_EDGE {
        mask_scale = MAX_STROKE_MASK_EDGE / disp_w;
        capped = true;
    }
    if disp_h * mask_scale > MAX_STROKE_MASK_EDGE {
        mask_scale = mask_scale.min(MAX_STROKE_MASK_EDGE / disp_h);
        capped = true;
    }
    mask_scale = mask_scale.max(0.25);
    let mw = (disp_w * mask_scale).ceil().clamp(2.0, MAX_STROKE_MASK_EDGE) as u32;
    let mh = (disp_h * mask_scale).ceil().clamp(2.0, MAX_STROKE_MASK_EDGE) as u32;
    let mut cov = vec![0u8; (mw as usize) * (mh as usize)];
    let radius_px = (radius_pt_disp * mask_scale).max(0.6);
    let to_local = |p: NormPoint| {
        let d = norm_to_display(p, ui_rot);
        NormPoint::new((d.x * wf - dx0) * mask_scale, (d.y * hf - dy0) * mask_scale)
    };
    for st in strokes {
        for_each_smooth_segment(st, upright_page_pt, to_local, |a, b| {
            deposit_coverage_capsule(&mut cov, mw, mh, a, b, radius_px);
        });
    }
    let mut rgba = vec![255u8; (mw as usize) * (mh as usize) * 4];
    for (i, &c) in cov.iter().enumerate() {
        rgba[i * 4 + 3] = c;
    }
    let rect = PdfRect::clamped(dx0 / wf, dy0 / hf, dx1 / wf, dy1 / hf);
    Some((rect, mw, mh, rgba, capped))
}

impl LiveStroke {
    pub fn begin(
        page_slot: usize,
        ui_rot: u8,
        highlighter: bool,
        color: AnnotColor,
        opacity: f32,
        width_pt: f32,
        upright_page_pt: (f32, f32),
        size: (u32, u32),
        start: NormPoint,
    ) -> Self {
        let len = (size.0 as usize) * (size.1 as usize);
        let rgba = vec![0u8; len * 4];
        let coverage = vec![0u8; len];
        let px = Pixels::new();
        let mut live = Self {
            page_slot,
            ui_rot: ui_rot % 4,
            highlighter,
            color,
            opacity,
            width_pt,
            upright_page_pt,
            points: vec![start],
            last_mid: start,
            rgba,
            coverage,
            size,
            px,
            last_dirty: None,
            shape: None,
        };
        live.last_dirty = live.draw_segment(start, start);
        live.px.set(live.size.0, live.size.1, live.rgba.clone());
        live
    }

    fn px_per_pt(&self) -> f32 {
        let denom = if self.ui_rot % 2 == 1 {
            self.upright_page_pt.1
        } else {
            self.upright_page_pt.0
        }
        .max(1.0);
        (self.size.0 as f32 / denom).max(0.25)
    }

    fn to_px(&self, p: NormPoint) -> NormPoint {
        let wf = self.size.0 as f32;
        let hf = self.size.1 as f32;
        let d = norm_to_display(p, self.ui_rot);
        NormPoint::new(d.x * wf, d.y * hf)
    }

    fn draw_segment(&mut self, a: NormPoint, b: NormPoint) -> Option<[u32; 4]> {
        let a_px = self.to_px(a);
        let b_px = self.to_px(b);
        let radius_px = (self.width_pt * 0.5 * self.px_per_pt()).max(0.6);
        draw_capsule_px(
            &mut self.rgba,
            Some(&mut self.coverage),
            self.size.0,
            self.size.1,
            a_px,
            b_px,
            radius_px,
            self.color.0,
            self.opacity,
        )
    }

    /// Append a normalized upright point (distance-filtered), paint its smoothed quadratic
    /// Bezier curve segment incrementally, and upload only the dirty sub-rectangle to the GPU.
    /// Returns `true` if a new segment was drawn and uploaded.
    pub fn push_point(&mut self, p: NormPoint) -> bool {
        let Some(&prev) = self.points.last() else {
            return false;
        };
        let min_d = super::SAMPLE_MIN_DIST_NORM;
        if prev.dist_sq(p) < min_d * min_d {
            return false;
        }
        let next_mid = midpoint(prev, p);
        let mut dirty = None;
        if self.points.len() == 1 {
            dirty = self.draw_segment(prev, next_mid);
        } else {
            let p0 = self.to_px(self.last_mid);
            let ctrl = self.to_px(prev);
            let p1 = self.to_px(next_mid);
            let radius_px = (self.width_pt * 0.5 * self.px_per_pt()).max(0.6);
            let (w, h) = self.size;
            let color = self.color.0;
            let opacity = self.opacity;
            let rgba = &mut self.rgba;
            let cov = &mut self.coverage;
            for_each_quad_chord(p0, ctrl, p1, |a, b| {
                let r = draw_capsule_px(rgba, Some(cov), w, h, a, b, radius_px, color, opacity);
                dirty = union_rect(dirty, r);
            });
        }
        self.last_mid = next_mid;
        self.points.push(p);
        if let Some(rect) = dirty {
            self.last_dirty = union_rect(self.last_dirty, Some(rect));
            self.px.update_rects(self.size.0, self.size.1, &self.rgba, &[rect]);
            return true;
        }
        false
    }

    /// Redraw the active snapped shape (or text-highlight bloom preview) at logical time `now`,
    /// including a subtle expanding snap confirmation pulse ring. Uses dirty-rect clear and
    /// partial GPU upload so 60 FPS morphs and live reshapes stay silky fast.
    pub fn render_snap_frame(&mut self, now: f64) {
        let Some(state) = self.shape.as_ref() else {
            return;
        };
        let Some(snapped) = state.snapped.as_ref() else {
            return;
        };
        let t_morph = state.morph_progress(now);
        let pulse = state.pulse_progress(now);
        let (w, h) = self.size;
        let prev_dirty = self.last_dirty.take();
        if let Some(rect) = prev_dirty {
            clear_rect_px(&mut self.rgba, Some(&mut self.coverage), w, h, rect);
        }

        let wf = w as f32;
        let hf = h as f32;
        let radius_px = (self.width_pt * 0.5 * self.px_per_pt()).max(0.6);
        let ui_rot = self.ui_rot;
        let page_pt = self.upright_page_pt;
        let to_px = |p: NormPoint| {
            let d = norm_to_display(p, ui_rot);
            NormPoint::new(d.x * wf, d.y * hf)
        };
        let mut new_dirty: Option<[u32; 4]> = None;
        let pulse_center_norm;

        match &snapped.result {
            super::shape::SnapResult::Shape(shape) => {
                pulse_center_norm = shape.pulse_center();
                let strokes = super::shape::morphed_shape_strokes(
                    shape,
                    &snapped.from_points,
                    t_morph,
                    page_pt,
                );
                let rgb = self.color.0;
                let opacity = self.opacity;
                let rgba = &mut self.rgba;
                let cov = &mut self.coverage;
                for st in &strokes {
                    for_each_smooth_segment(st, page_pt, to_px, |a, b| {
                        let r = draw_capsule_px(rgba, Some(cov), w, h, a, b, radius_px, rgb, opacity);
                        new_dirty = union_rect(new_dirty, r);
                    });
                }
            }
            super::shape::SnapResult::TextHighlight { rects } => {
                // Fade out the wavy raw stroke cleanly while blooming crisp Multiply rects.
                let inv = (1.0 - t_morph).clamp(0.0, 1.0);
                if inv > 0.02 && snapped.from_points.len() >= 2 {
                    let rgb = self.color.0;
                    let op = self.opacity * inv;
                    let rgba = &mut self.rgba;
                    let cov = &mut self.coverage;
                    for_each_smooth_segment(&snapped.from_points, page_pt, to_px, |a, b| {
                        let r = draw_capsule_px(rgba, Some(cov), w, h, a, b, radius_px, rgb, op);
                        new_dirty = union_rect(new_dirty, r);
                    });
                }
                let mut cx = 0.0_f32;
                let mut cy = 0.0_f32;
                let target_op = super::HIGHLIGHT_OPACITY * t_morph;
                for &r in rects.iter() {
                    let mid_y = r.y + r.h * 0.5;
                    let half_h = (r.h * 0.5) * (0.35 + 0.65 * t_morph);
                    let anim_r = PdfRect::clamped(r.x, mid_y - half_h, r.x + r.w, mid_y + half_h);
                    let dr = norm_rect_to_display(anim_r, ui_rot);
                    fill_rect(&mut self.rgba, w, h, dr, self.color.0, target_op);
                    let x0 = (dr.x * wf).floor().max(0.0) as u32;
                    let y0 = (dr.y * hf).floor().max(0.0) as u32;
                    let x1 = ((dr.x + dr.w) * wf).ceil().min(wf) as u32;
                    let y1 = ((dr.y + dr.h) * hf).ceil().min(hf) as u32;
                    if x1 > x0 && y1 > y0 {
                        new_dirty = union_rect(new_dirty, Some([x0, y0, x1 - x0, y1 - y0]));
                    }
                    cx += r.x + r.w * 0.5;
                    cy += mid_y;
                }
                let denom = rects.len().max(1) as f32;
                pulse_center_norm = NormPoint::new(cx / denom, cy / denom);
            }
        }

        // Subtle expanding snap confirmation ring.
        if let Some(p) = pulse {
            let eased = super::shape::ease_out_cubic(p);
            let ring_r = (7.0 + 22.0 * eased) * (self.px_per_pt() * 0.75).clamp(0.75, 1.8);
            let ring_a = 0.42 * (1.0 - eased);
            let ring_rgb = if self.highlighter {
                // Slightly deeper accent hue so the ring reads clearly over bright yellow.
                [38, 92, 232]
            } else {
                self.color.0
            };
            let pr = draw_pulse_ring(
                &mut self.rgba,
                w,
                h,
                to_px(pulse_center_norm),
                ring_r,
                2.0,
                ring_rgb,
                ring_a,
            );
            new_dirty = union_rect(new_dirty, pr);
        }

        self.last_dirty = new_dirty;
        let upload = union_rect(prev_dirty, new_dirty);
        if let Some(rect) = upload {
            self.px.update_rects(w, h, &self.rgba, &[rect]);
        }
    }
}
