//! Fast anti-aliased software rasterizer for PDF annotation overlays.
//!
//! Draws committed annotations into at most two cached RGBA buffers per page:
//! - `multiply`: highlights & highlighter brush strokes (composited with `BlendMode::Multiply`
//!   so underlying PDF text stays razor-sharp and pitch-black)
//! - `normal`: pen strokes, underlines, strikethroughs, and the active selection outline
//!
//! Also supports O(segment_area) incremental capsule drawing into a `LiveStroke` buffer
//! during freehand drags, avoiding full-page re-rasterization on every pointer move.

use super::{
    AnnotColor, AnnotKind, Annotation, LiveStroke, MarkupKind, NormPoint, norm_rect_to_display,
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

/// Draw a 1.5–2px crisp dashed/solid selection border around a rect.
fn stroke_selection_rect(buf: &mut [u8], w: u32, h: u32, r: PdfRect, rgb: [u8; 3]) {
    let t_x = (2.0 / w.max(1) as f32).min(0.02);
    let t_y = (2.0 / h.max(1) as f32).min(0.02);
    let pad_x = t_x * 1.5;
    let pad_y = t_y * 1.5;
    let expanded = PdfRect::clamped(
        r.x - pad_x,
        r.y - pad_y,
        r.x + r.w + pad_x,
        r.y + r.h + pad_y,
    );
    let top = PdfRect {
        h: t_y,
        ..expanded
    };
    let bot = PdfRect {
        y: (expanded.y + expanded.h - t_y).max(0.0),
        h: t_y,
        ..expanded
    };
    let left = PdfRect {
        w: t_x,
        ..expanded
    };
    let right = PdfRect {
        x: (expanded.x + expanded.w - t_x).max(0.0),
        w: t_x,
        ..expanded
    };
    for edge in [top, bot, left, right] {
        fill_rect(buf, w, h, edge, rgb, 0.85);
    }
}

/// Draw an anti-aliased round-capped capsule segment in pixel space.
/// When `coverage` is `Some`, uses max-coverage compositing so overlapping segments inside a
/// single stroke have uniform opacity (no dark beads at bends/joints).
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
) {
    let r = radius_px.max(0.5);
    let aa = 1.0_f32;
    let pad = r + aa;
    let x0 = (a_px.x.min(b_px.x) - pad).floor().max(0.0) as u32;
    let y0 = (a_px.y.min(b_px.y) - pad).floor().max(0.0) as u32;
    let x1 = (a_px.x.max(b_px.x) + pad).ceil().min(w as f32) as u32;
    let y1 = (a_px.y.max(b_px.y) + pad).ceil().min(h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let outer_sq = (r + aa) * (r + aa);
    let stride = w as usize;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row = (y as usize) * stride;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let d_sq = point_to_segment_dist_sq(NormPoint::new(px, py), a_px, b_px);
            if d_sq > outer_sq {
                continue;
            }
            let d = d_sq.sqrt();
            let cov = (r + 0.5 - d).clamp(0.0, 1.0);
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
        }
    }
}

/// Draw a full polyline stroke using max-coverage into a scratch mask, then composite once
/// onto `dst` with `opacity` so self-overlapping strokes remain completely uniform.
fn draw_stroke(
    dst: &mut [u8],
    scratch_cov: &mut Vec<u8>,
    w: u32,
    h: u32,
    points: &[NormPoint],
    ui_rot: u8,
    radius_px: f32,
    rgb: [u8; 3],
    opacity: f32,
) {
    if points.is_empty() {
        return;
    }
    let wf = w as f32;
    let hf = h as f32;
    let to_px = |p: NormPoint| {
        let d = norm_to_display(p, ui_rot);
        NormPoint::new(d.x * wf, d.y * hf)
    };
    let len = (w as usize) * (h as usize);
    if opacity < 0.99 || points.len() > 2 {
        // Compute tight bounding box in pixel space so we don't clear/scan the whole page buffer.
        let mut bx0 = f32::INFINITY;
        let mut by0 = f32::INFINITY;
        let mut bx1 = f32::NEG_INFINITY;
        let mut by1 = f32::NEG_INFINITY;
        for &p in points {
            let q = to_px(p);
            bx0 = bx0.min(q.x);
            by0 = by0.min(q.y);
            bx1 = bx1.max(q.x);
            by1 = by1.max(q.y);
        }
        let pad = radius_px + 2.0;
        let x0 = (bx0 - pad).floor().max(0.0) as u32;
        let y0 = (by0 - pad).floor().max(0.0) as u32;
        let x1 = (bx1 + pad).ceil().min(wf) as u32;
        let y1 = (by1 + pad).ceil().min(hf) as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let lw = x1 - x0;
        let lh = y1 - y0;
        let local_len = (lw as usize) * (lh as usize);
        scratch_cov.clear();
        scratch_cov.resize(local_len, 0);
        let ox = x0 as f32;
        let oy = y0 as f32;
        let local_px = |p: NormPoint| {
            let q = to_px(p);
            NormPoint::new(q.x - ox, q.y - oy)
        };
        if points.len() == 1 {
            let a = local_px(points[0]);
            deposit_coverage_capsule(scratch_cov, lw, lh, a, a, radius_px);
        } else {
            for pair in points.windows(2) {
                deposit_coverage_capsule(
                    scratch_cov,
                    lw,
                    lh,
                    local_px(pair[0]),
                    local_px(pair[1]),
                    radius_px,
                );
            }
        }
        let stride = w as usize;
        for ly in 0..lh {
            let dst_row = ((y0 + ly) as usize) * stride;
            let cov_row = (ly as usize) * (lw as usize);
            for lx in 0..lw {
                let c = scratch_cov[cov_row + lx as usize];
                if c == 0 {
                    continue;
                }
                let idx = (dst_row + (x0 + lx) as usize) * 4;
                let px: &mut [u8; 4] = (&mut dst[idx..idx + 4]).try_into().unwrap();
                blend_over(px, rgb, (c as f32 / 255.0) * opacity);
            }
        }
    } else {
        let _ = len;
        if points.len() == 1 {
            let a = to_px(points[0]);
            draw_capsule_px(dst, None, w, h, a, a, radius_px, rgb, opacity);
        } else {
            for pair in points.windows(2) {
                draw_capsule_px(
                    dst,
                    None,
                    w,
                    h,
                    to_px(pair[0]),
                    to_px(pair[1]),
                    radius_px,
                    rgb,
                    opacity,
                );
            }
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
    let outer_sq = pad * pad;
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
            let cov = (r + 0.5 - d_sq.sqrt()).clamp(0.0, 1.0);
            let u = (cov * 255.0).round() as u8;
            let slot = &mut cov_buf[row + x as usize];
            if u > *slot {
                *slot = u;
            }
        }
    }
}

/// Rasterize all non-base-raster committed annotations on a page into optional
/// `(multiply_rgba, normal_rgba)` buffers. Returns `None` for any empty layer so
/// pages without highlights or pen strokes allocate zero GPU textures.
pub fn raster_page_overlays(
    annots: &[Annotation],
    (w, h): (u32, u32),
    ui_rot: u8,
    upright_page_pt: (f32, f32),
    selected_id: Option<u64>,
) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let byte_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if byte_len == 0 {
        return (None, None);
    }
    let mut mul_buf: Option<Vec<u8>> = None;
    let mut norm_buf: Option<Vec<u8>> = None;
    let mut scratch_cov = Vec::new();
    let px_per_pt = ((w as f32) / if ui_rot % 2 == 1 {
        upright_page_pt.1
    } else {
        upright_page_pt.0
    }
    .max(1.0))
    .max(0.25);

    for a in annots {
        let is_selected = selected_id == Some(a.id);
        if a.in_base_raster {
            if is_selected {
                let buf = norm_buf.get_or_insert_with(|| vec![0u8; byte_len]);
                let dr = norm_rect_to_display(a.bbox, ui_rot);
                stroke_selection_rect(buf, w, h, dr, [31, 75, 255]);
            }
            continue;
        }
        match &a.kind {
            AnnotKind::Markup { kind, rects } => match kind {
                MarkupKind::Highlight => {
                    let buf = mul_buf.get_or_insert_with(|| vec![0u8; byte_len]);
                    for &r in rects.iter() {
                        let dr = norm_rect_to_display(r, ui_rot);
                        fill_rect(buf, w, h, dr, a.color.0, a.opacity);
                    }
                }
                MarkupKind::Underline => {
                    let buf = norm_buf.get_or_insert_with(|| vec![0u8; byte_len]);
                    for &r in rects.iter() {
                        let thickness = (r.h * 0.11).clamp(0.0018, 0.012);
                        let line = PdfRect::clamped(
                            r.x,
                            (r.y + r.h - thickness * 1.4).max(r.y),
                            r.x + r.w,
                            (r.y + r.h - thickness * 0.4).min(1.0),
                        );
                        let dr = norm_rect_to_display(line, ui_rot);
                        fill_rect(buf, w, h, dr, a.color.0, 0.95);
                    }
                }
                MarkupKind::StrikeOut => {
                    let buf = norm_buf.get_or_insert_with(|| vec![0u8; byte_len]);
                    for &r in rects.iter() {
                        let thickness = (r.h * 0.10).clamp(0.0018, 0.012);
                        let mid = r.y + r.h * 0.5;
                        let line = PdfRect::clamped(
                            r.x,
                            mid - thickness * 0.5,
                            r.x + r.w,
                            mid + thickness * 0.5,
                        );
                        let dr = norm_rect_to_display(line, ui_rot);
                        fill_rect(buf, w, h, dr, a.color.0, 0.95);
                    }
                }
            },
            AnnotKind::Ink {
                highlighter,
                width_pt,
                strokes,
            } => {
                let buf = if *highlighter {
                    mul_buf.get_or_insert_with(|| vec![0u8; byte_len])
                } else {
                    norm_buf.get_or_insert_with(|| vec![0u8; byte_len])
                };
                let radius_px = (*width_pt * 0.5 * px_per_pt).max(0.6);
                for st in strokes.iter() {
                    draw_stroke(
                        buf,
                        &mut scratch_cov,
                        w,
                        h,
                        st,
                        ui_rot,
                        radius_px,
                        a.color.0,
                        a.opacity,
                    );
                }
            }
        }
        if is_selected {
            let buf = norm_buf.get_or_insert_with(|| vec![0u8; byte_len]);
            let dr = norm_rect_to_display(a.bbox, ui_rot);
            stroke_selection_rect(buf, w, h, dr, [31, 75, 255]);
        }
    }
    (mul_buf, norm_buf)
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
            rgba,
            coverage,
            size,
            px,
        };
        live.draw_segment(start, start);
        live.upload();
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

    fn draw_segment(&mut self, a: NormPoint, b: NormPoint) {
        let wf = self.size.0 as f32;
        let hf = self.size.1 as f32;
        let ad = norm_to_display(a, self.ui_rot);
        let bd = norm_to_display(b, self.ui_rot);
        let a_px = NormPoint::new(ad.x * wf, ad.y * hf);
        let b_px = NormPoint::new(bd.x * wf, bd.y * hf);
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
        );
    }

    /// Append a normalized upright point (distance-filtered) and incrementally paint its segment.
    /// Returns `true` if a new segment was drawn and uploaded to the GPU texture.
    pub fn push_point(&mut self, p: NormPoint) -> bool {
        let Some(&prev) = self.points.last() else {
            return false;
        };
        let min_d = super::SAMPLE_MIN_DIST_NORM;
        if prev.dist_sq(p) < min_d * min_d {
            return false;
        }
        self.points.push(p);
        self.draw_segment(prev, p);
        self.upload();
        true
    }

    fn upload(&self) {
        self.px.set(self.size.0, self.size.1, self.rgba.clone());
    }
}
