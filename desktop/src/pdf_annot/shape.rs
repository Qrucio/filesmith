//! GoodNotes / Apple Notes-style hold-to-snap shape recognition, highlighter
//! text-aware snapping, morph interpolation, and post-snap live reshaping.
//!
//! All geometric analysis runs in isotropic upright **PDF points**
//! (`(nx * page_w_pt, ny * page_h_pt)`) so circles stay circular, squares stay
//! square, and angles remain exact on Letter, A4, landscape, and rotated pages.

use super::{NormPoint, merge_line_rects, simplify_rdp};
use crate::pdf_text::{PdfRect, PdfTextRun};
use std::f32::consts::{PI, TAU};

/// Dwell time while holding the pen still before triggering shape recognition.
pub const PEN_HOLD_SECS: f64 = 0.36;
/// Dwell time while holding the highlighter still before triggering text/line snap.
pub const HIGHLIGHTER_HOLD_SECS: f64 = 0.32;
/// Maximum pointer drift (in isotropic PDF points) considered "holding still".
pub const HOLD_STILL_RADIUS_PT: f32 = 5.5;
/// Duration of the smooth morph animation from raw ink to recognized shape.
pub const SNAP_MORPH_SECS: f64 = 0.16;
/// Duration of the subtle snap confirmation pulse ring.
pub const SNAP_PULSE_SECS: f64 = 0.28;
/// Angle snap tolerance (degrees) for horizontal, vertical, and 45° lines/arrows.
pub const LINE_ANGLE_SNAP_DEG: f32 = 6.5;
/// Minimum total stroke arc length (pt) eligible for pen shape recognition.
pub const MIN_SHAPE_LEN_PT: f32 = 16.0;
/// Number of resampled vertices used for smooth closed ellipses/circles and morphing.
pub const ELLIPSE_SEGMENTS: usize = 64;
const MORPH_SAMPLES: usize = 64;
/// Minimum interior turning angle (degrees) at which a polyline is treated as sharp-cornered.
const SHARP_TURN_MIN_DEG: f32 = 28.0;

/// Smooth cubic ease-out `1 - (1 - t)^3`.
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

/// Convert a normalized upright point into isotropic PDF point coordinates.
#[inline]
fn to_pt(p: NormPoint, page_pt: (f32, f32)) -> [f32; 2] {
    [p.x * page_pt.0.max(1.0), p.y * page_pt.1.max(1.0)]
}

/// Convert an isotropic PDF point coordinate back to clamped normalized upright coords.
#[inline]
fn from_pt(p: [f32; 2], page_pt: (f32, f32)) -> NormPoint {
    NormPoint::clamped(p[0] / page_pt.0.max(1.0), p[1] / page_pt.1.max(1.0))
}

#[inline]
fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

#[inline]
fn dist_sq(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    dx * dx + dy * dy
}

#[inline]
fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

#[inline]
fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

#[inline]
fn scale(a: [f32; 2], k: f32) -> [f32; 2] {
    [a[0] * k, a[1] * k]
}

#[inline]
fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

#[inline]
fn cross(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

#[inline]
fn lerp_pt(a: NormPoint, b: NormPoint, t: f32) -> NormPoint {
    NormPoint::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

#[inline]
fn point_seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let ab = sub(b, a);
    let len_sq = dot(ab, ab);
    if len_sq <= 1e-8 {
        return dist(p, a);
    }
    let t = (dot(sub(p, a), ab) / len_sq).clamp(0.0, 1.0);
    dist(p, [a[0] + t * ab[0], a[1] + t * ab[1]])
}

fn arc_length(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Resample a polyline to `n` equidistant points along its arc length.
pub fn resample_polyline(pts: &[[f32; 2]], n: usize) -> Vec<[f32; 2]> {
    if pts.is_empty() || n == 0 {
        return Vec::new();
    }
    if pts.len() == 1 || n == 1 {
        return vec![pts[0]; n];
    }
    let total = arc_length(pts);
    if total <= 1e-5 {
        return vec![pts[0]; n];
    }
    let step = total / (n - 1) as f32;
    let mut out = Vec::with_capacity(n);
    out.push(pts[0]);
    let mut seg = 0usize;
    let mut seg_start_dist = 0.0_f32;
    for i in 1..(n - 1) {
        let target = step * i as f32;
        while seg + 1 < pts.len() {
            let d = dist(pts[seg], pts[seg + 1]);
            if seg_start_dist + d >= target || seg + 2 == pts.len() {
                let frac = if d > 1e-6 {
                    ((target - seg_start_dist) / d).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                out.push([
                    pts[seg][0] + (pts[seg + 1][0] - pts[seg][0]) * frac,
                    pts[seg][1] + (pts[seg + 1][1] - pts[seg][1]) * frac,
                ]);
                break;
            }
            seg_start_dist += d;
            seg += 1;
        }
    }
    out.push(*pts.last().unwrap());
    out
}

/// Resample a normalized polyline to `n` equidistant points in isotropic point space.
pub fn resample_norm(points: &[NormPoint], n: usize, page_pt: (f32, f32)) -> Vec<NormPoint> {
    let pts: Vec<[f32; 2]> = points.iter().map(|&p| to_pt(p, page_pt)).collect();
    resample_polyline(&pts, n)
        .into_iter()
        .map(|p| from_pt(p, page_pt))
        .collect()
}

/// Signed shoelace area of a closed polygon (positive for CW in +Y-down coordinates).
fn signed_area(pts: &[[f32; 2]]) -> f32 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut s = 0.0_f32;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        s += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * s
}

/// Total winding angle around `center` divided by `2π` (detects spirals / multi-loops).
fn winding_revolutions(pts: &[[f32; 2]], center: [f32; 2]) -> f32 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0_f32;
    let mut prev_a = (pts[0][1] - center[1]).atan2(pts[0][0] - center[0]);
    for &p in &pts[1..] {
        if dist_sq(p, center) < 4.0 {
            continue;
        }
        let a = (p[1] - center[1]).atan2(p[0] - center[0]);
        let mut da = a - prev_a;
        while da > PI {
            da -= TAU;
        }
        while da < -PI {
            da += TAU;
        }
        sum += da;
        prev_a = a;
    }
    (sum / TAU).abs()
}

/// Snap an angle in radians to the nearest multiple of `step_rad` if within `tol_rad`.
fn snap_angle_step(angle: f32, step_rad: f32, tol_rad: f32) -> f32 {
    let k = (angle / step_rad).round();
    let snapped = k * step_rad;
    if (angle - snapped).abs() <= tol_rad {
        snapped
    } else {
        angle
    }
}

/// Snap a line endpoint `(start -> end)` to horizontal, vertical, or 45° when within tolerance.
pub fn snap_line_endpoint(
    start: NormPoint,
    end: NormPoint,
    page_pt: (f32, f32),
    allow_45: bool,
) -> NormPoint {
    let a = to_pt(start, page_pt);
    let b = to_pt(end, page_pt);
    let d = sub(b, a);
    let len = dist(a, b);
    if len < 6.0 {
        return end;
    }
    let angle = d[1].atan2(d[0]);
    let step = if allow_45 {
        PI * 0.25
    } else {
        PI * 0.5
    };
    let tol = LINE_ANGLE_SNAP_DEG.to_radians();
    let snapped = snap_angle_step(angle, step, tol);
    if (snapped - angle).abs() < 1e-6 {
        return end;
    }
    let p = [a[0] + len * snapped.cos(), a[1] + len * snapped.sin()];
    from_pt(p, page_pt)
}

/// Compute symmetric V-barb arrow head endpoints `(barb_left, barb_right)` at `tip`.
pub fn arrow_barbs(tail: NormPoint, tip: NormPoint, page_pt: (f32, f32)) -> (NormPoint, NormPoint) {
    let a = to_pt(tail, page_pt);
    let b = to_pt(tip, page_pt);
    let d = sub(b, a);
    let len = dist(a, b).max(1.0);
    let back = [-d[0] / len, -d[1] / len];
    let head_len = (len * 0.22).clamp(10.0, 26.0);
    let theta = 28.0_f32.to_radians();
    let (s, c) = theta.sin_cos();
    let l = [
        b[0] + head_len * (back[0] * c - back[1] * s),
        b[1] + head_len * (back[0] * s + back[1] * c),
    ];
    let r = [
        b[0] + head_len * (back[0] * c + back[1] * s),
        b[1] + head_len * (-back[0] * s + back[1] * c),
    ];
    (from_pt(l, page_pt), from_pt(r, page_pt))
}

/// Recognize whether a polyline is a sharp-cornered closed geometric polygon (triangle,
/// rect, square, diamond, quad, pentagon, hexagon) that MUST keep crisp straight segments
/// instead of midpoint quadratic Bezier smoothing.
///
/// Open freehand ink (including 3-point L-bends) and smooth high-resolution curves
/// (ellipses/circles) continue to take the silky quadratic spline path. Lines and arrows
/// are emitted as 2-point strokes so they are always crisp straight segments.
pub fn is_sharp_polyline(points: &[NormPoint], page_pt: (f32, f32)) -> bool {
    let n = points.len();
    // Closed polygon with 3..=12 unique vertices: [v0, v1, ..., v0].
    if !(4..=13).contains(&n) {
        return false;
    }
    if points[0].dist_sq(points[n - 1]) > 1e-6 {
        return false;
    }
    let min_cos = (180.0 - SHARP_TURN_MIN_DEG).to_radians().cos();
    let mut turn_count = 0usize;
    for i in 1..(n - 1) {
        let a = to_pt(points[i - 1], page_pt);
        let b = to_pt(points[i], page_pt);
        let c = to_pt(points[i + 1], page_pt);
        let u = sub(a, b);
        let v = sub(c, b);
        let lu = (u[0] * u[0] + u[1] * u[1]).sqrt();
        let lv = (v[0] * v[0] + v[1] * v[1]).sqrt();
        if lu < 1.5 || lv < 1.5 {
            return false;
        }
        let cos_interior = (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0);
        // If any interior vertex is nearly collinear/gently curved, treat as smooth curve.
        if cos_interior < min_cos {
            return false;
        }
        turn_count += 1;
    }
    turn_count > 0
}

/// A crisp geometric shape produced by hold-to-snap recognition.
#[derive(Clone, Debug, PartialEq)]
pub enum RecognizedShape {
    Line {
        start: NormPoint,
        end: NormPoint,
        allow_45_snap: bool,
    },
    Arrow {
        tail: NormPoint,
        tip: NormPoint,
    },
    Rect {
        center: NormPoint,
        half_w_pt: f32,
        half_h_pt: f32,
        angle: f32,
        /// Opposite corner held stationary during live post-snap reshape.
        anchor: NormPoint,
    },
    Ellipse {
        center: NormPoint,
        rx_pt: f32,
        ry_pt: f32,
        angle: f32,
        /// Opposite bounding corner held stationary during live post-snap reshape.
        anchor: NormPoint,
    },
    Polygon {
        /// Ordered vertices (not duplicated at the end).
        vertices: Vec<NormPoint>,
        /// Centroid of the initial polygon for uniform scaling on live reshape.
        center: NormPoint,
        /// Base vertices at snap time (used for clean drift-free reshape).
        base_vertices: Vec<NormPoint>,
        /// Initial vector from `center` to pointer at snap time.
        base_handle_pt: [f32; 2],
    },
}

impl RecognizedShape {
    /// Center/focal point for the subtle snap confirmation pulse ring.
    pub fn pulse_center(&self) -> NormPoint {
        match self {
            Self::Line { end, .. } => *end,
            Self::Arrow { tip, .. } => *tip,
            Self::Rect { center, .. }
            | Self::Ellipse { center, .. }
            | Self::Polygon { center, .. } => *center,
        }
    }

    /// Corner/vertices of a `Rect` in normalized upright coordinates `[TL, TR, BR, BL]`.
    pub fn rect_corners(&self, page_pt: (f32, f32)) -> Option<[NormPoint; 4]> {
        let Self::Rect {
            center,
            half_w_pt,
            half_h_pt,
            angle,
            ..
        } = *self
        else {
            return None;
        };
        let c = to_pt(center, page_pt);
        let (s, cs) = angle.sin_cos();
        let u = [cs * half_w_pt, s * half_w_pt];
        let v = [-s * half_h_pt, cs * half_h_pt];
        Some([
            from_pt(sub(sub(c, u), v), page_pt),
            from_pt(sub(add(c, u), v), page_pt),
            from_pt(add(add(c, u), v), page_pt),
            from_pt(add(sub(c, u), v), page_pt),
        ])
    }

    /// Convert the shape into standard PDF `/InkList` polylines.
    ///
    /// Sharp shapes emit crisp cornered polylines (and arrows emit 3 two-point
    /// strokes so the tip and barbs stay razor-sharp in every PDF viewer).
    /// Ellipses/circles emit a smooth high-resolution closed loop.
    pub fn to_strokes(&self, page_pt: (f32, f32)) -> Box<[Box<[NormPoint]>]> {
        match self {
            Self::Line { start, end, .. } => Box::new([Box::new([*start, *end])]),
            Self::Arrow { tail, tip } => {
                let (bl, br) = arrow_barbs(*tail, *tip, page_pt);
                Box::new([
                    Box::new([*tail, *tip]),
                    Box::new([*tip, bl]),
                    Box::new([*tip, br]),
                ])
            }
            Self::Rect { .. } => {
                let [p0, p1, p2, p3] = self.rect_corners(page_pt).unwrap();
                Box::new([Box::new([p0, p1, p2, p3, p0])])
            }
            Self::Ellipse {
                center,
                rx_pt,
                ry_pt,
                angle,
                ..
            } => {
                let c = to_pt(*center, page_pt);
                let (s, cs) = angle.sin_cos();
                let mut pts = Vec::with_capacity(ELLIPSE_SEGMENTS + 1);
                for i in 0..=ELLIPSE_SEGMENTS {
                    let t = (i as f32 / ELLIPSE_SEGMENTS as f32) * TAU;
                    let lx = rx_pt * t.cos();
                    let ly = ry_pt * t.sin();
                    pts.push(from_pt(
                        [c[0] + lx * cs - ly * s, c[1] + lx * s + ly * cs],
                        page_pt,
                    ));
                }
                Box::new([pts.into_boxed_slice()])
            }
            Self::Polygon { vertices, .. } => {
                if vertices.is_empty() {
                    return Box::new([]);
                }
                let mut closed = Vec::with_capacity(vertices.len() + 1);
                closed.extend_from_slice(vertices);
                closed.push(vertices[0]);
                Box::new([closed.into_boxed_slice()])
            }
        }
    }

    /// Primary contour polyline used for smooth morph interpolation.
    pub fn primary_contour(&self, page_pt: (f32, f32)) -> Vec<NormPoint> {
        let strokes = self.to_strokes(page_pt);
        strokes.first().map(|s| s.to_vec()).unwrap_or_default()
    }

    /// Reshape the snapped shape smoothly while the user keeps holding and dragging.
    pub fn reshape(&mut self, pointer: NormPoint, page_pt: (f32, f32)) {
        match self {
            Self::Line {
                start,
                end,
                allow_45_snap,
            } => {
                *end = snap_line_endpoint(*start, pointer, page_pt, *allow_45_snap);
            }
            Self::Arrow { tail, tip } => {
                *tip = snap_line_endpoint(*tail, pointer, page_pt, true);
            }
            Self::Rect {
                center,
                half_w_pt,
                half_h_pt,
                angle,
                anchor,
            } => {
                let a = to_pt(*anchor, page_pt);
                let p = to_pt(pointer, page_pt);
                let d = sub(p, a);
                let (s, cs) = angle.sin_cos();
                let mut w = dot(d, [cs, s]).abs().max(8.0);
                let mut h = dot(d, [-s, cs]).abs().max(8.0);
                let sx = if dot(d, [cs, s]) >= 0.0 { 1.0 } else { -1.0 };
                let sy = if dot(d, [-s, cs]) >= 0.0 { 1.0 } else { -1.0 };
                // Soft square snap when aspect ratio is close to 1:1.
                let ratio = w / h.max(1e-3);
                if (0.90..=1.11).contains(&ratio) {
                    let sq = (w + h) * 0.5;
                    w = sq;
                    h = sq;
                }
                let u = [cs * w * 0.5 * sx, s * w * 0.5 * sx];
                let v = [-s * h * 0.5 * sy, cs * h * 0.5 * sy];
                *center = from_pt(add(add(a, u), v), page_pt);
                *half_w_pt = w * 0.5;
                *half_h_pt = h * 0.5;
            }
            Self::Ellipse {
                center,
                rx_pt,
                ry_pt,
                angle,
                anchor,
            } => {
                let a = to_pt(*anchor, page_pt);
                let p = to_pt(pointer, page_pt);
                let d = sub(p, a);
                let (s, cs) = angle.sin_cos();
                let mut w = dot(d, [cs, s]).abs().max(10.0);
                let mut h = dot(d, [-s, cs]).abs().max(10.0);
                let sx = if dot(d, [cs, s]) >= 0.0 { 1.0 } else { -1.0 };
                let sy = if dot(d, [-s, cs]) >= 0.0 { 1.0 } else { -1.0 };
                // Soft circle snap when diameters are close to 1:1.
                let ratio = w / h.max(1e-3);
                if (0.90..=1.11).contains(&ratio) {
                    let diam = (w + h) * 0.5;
                    w = diam;
                    h = diam;
                }
                let u = [cs * w * 0.5 * sx, s * w * 0.5 * sx];
                let v = [-s * h * 0.5 * sy, cs * h * 0.5 * sy];
                *center = from_pt(add(add(a, u), v), page_pt);
                *rx_pt = w * 0.5;
                *ry_pt = h * 0.5;
            }
            Self::Polygon {
                vertices,
                center,
                base_vertices,
                base_handle_pt,
            } => {
                let c = to_pt(*center, page_pt);
                let cur = sub(to_pt(pointer, page_pt), c);
                let base_len = (base_handle_pt[0].hypot(base_handle_pt[1])).max(8.0);
                let cur_len = cur[0].hypot(cur[1]).max(6.0);
                let k = (cur_len / base_len).clamp(0.25, 4.0);
                let base_ang = base_handle_pt[1].atan2(base_handle_pt[0]);
                let cur_ang = cur[1].atan2(cur[0]);
                let delta_ang = cur_ang - base_ang;
                let (s, cs) = delta_ang.sin_cos();
                vertices.clear();
                for &bv in base_vertices.iter() {
                    let rel = sub(to_pt(bv, page_pt), c);
                    let rot = [
                        (rel[0] * cs - rel[1] * s) * k,
                        (rel[0] * s + rel[1] * cs) * k,
                    ];
                    vertices.push(from_pt(add(c, rot), page_pt));
                }
            }
        }
    }
}

/// Result of hold-to-snap recognition for either Pen or Highlighter.
#[derive(Clone, Debug, PartialEq)]
pub enum SnapResult {
    Shape(RecognizedShape),
    TextHighlight { rects: Box<[PdfRect]> },
}

/// Live hold-to-snap & morph state attached to an active `LiveStroke`.
#[derive(Clone, Debug)]
pub struct ShapeLiveState {
    /// Anchor position where the current stillness window began.
    pub hold_anchor: NormPoint,
    /// Logical clock timestamp when pointer last settled within `HOLD_STILL_RADIUS_PT`.
    pub hold_since: f64,
    /// Prevent repeatedly running recognition on an unrecognized scribble until the user moves.
    pub attempted: bool,
    /// Populated once recognition/snapping succeeds.
    pub snapped: Option<SnappedLive>,
}

/// Active snapped shape/highlight preview during live hold/morph/reshape.
#[derive(Clone, Debug)]
pub struct SnappedLive {
    pub result: SnapResult,
    /// Resampled original freehand ink used for smooth morph interpolation.
    pub from_points: Vec<NormPoint>,
    /// Logical clock timestamp when snap triggered.
    pub snap_at: f64,
    /// Original stroke start point (used to expand highlighter text spans on drag).
    pub origin_start: NormPoint,
    /// Stroke anchor point (last point of the pre-snap stroke).
    pub stroke_end: NormPoint,
    /// Whether the morph + pulse animation has finished completely.
    pub anim_done: bool,
}

impl ShapeLiveState {
    pub fn new(start: NormPoint, now: f64) -> Self {
        Self {
            hold_anchor: start,
            hold_since: now,
            attempted: false,
            snapped: None,
        }
    }

    /// Update hold tracking on pointer movement while NOT yet snapped.
    /// Returns `true` if the dwell deadline was reset (moved past `HOLD_STILL_RADIUS_PT`).
    pub fn track_move(&mut self, norm: NormPoint, now: f64, page_pt: (f32, f32)) -> bool {
        let d = dist(to_pt(self.hold_anchor, page_pt), to_pt(norm, page_pt));
        if d > HOLD_STILL_RADIUS_PT {
            self.hold_anchor = norm;
            self.hold_since = now;
            self.attempted = false;
            return true;
        }
        false
    }

    /// Morph progress `0.0..=1.0` (eased) at logical clock `now`.
    pub fn morph_progress(&self, now: f64) -> f32 {
        let Some(sn) = self.snapped.as_ref() else {
            return 0.0;
        };
        let raw = ((now - sn.snap_at) / SNAP_MORPH_SECS).clamp(0.0, 1.0) as f32;
        ease_out_cubic(raw)
    }

    /// Snap confirmation pulse progress `0.0..=1.0`, or `None` once finished.
    pub fn pulse_progress(&self, now: f64) -> Option<f32> {
        let sn = self.snapped.as_ref()?;
        let t = ((now - sn.snap_at) / SNAP_PULSE_SECS) as f32;
        (0.0..1.0).contains(&t).then_some(t)
    }
}

/// Build the strokes to render for a live `RecognizedShape` at morph progress `t ∈ [0..=1]`.
pub fn morphed_shape_strokes(
    shape: &RecognizedShape,
    from_points: &[NormPoint],
    t: f32,
    page_pt: (f32, f32),
) -> Vec<Vec<NormPoint>> {
    if t >= 0.999 || from_points.len() < 2 {
        return shape
            .to_strokes(page_pt)
            .iter()
            .map(|s| s.to_vec())
            .collect();
    }
    match shape {
        RecognizedShape::Arrow { tail, tip } => {
            // Morph shaft smoothly toward [tail -> tip] while unfurling the V-barb head.
            let target_shaft = resample_norm(&[*tail, *tip], MORPH_SAMPLES, page_pt);
            let from = if from_points.len() == MORPH_SAMPLES {
                from_points.to_vec()
            } else {
                resample_norm(from_points, MORPH_SAMPLES, page_pt)
            };
            let shaft: Vec<NormPoint> = from
                .iter()
                .zip(target_shaft.iter())
                .map(|(&a, &b)| lerp_pt(a, b, t))
                .collect();
            let (bl, br) = arrow_barbs(*tail, *tip, page_pt);
            let head_t = ((t - 0.18) / 0.82).clamp(0.0, 1.0);
            let mut out = vec![shaft];
            if head_t > 0.02 {
                out.push(vec![*tip, lerp_pt(*tip, bl, head_t)]);
                out.push(vec![*tip, lerp_pt(*tip, br, head_t)]);
            }
            out
        }
        _ => {
            let contour = shape.primary_contour(page_pt);
            if contour.len() < 2 {
                return Vec::new();
            }
            let from = if from_points.len() == MORPH_SAMPLES {
                from_points.to_vec()
            } else {
                resample_norm(from_points, MORPH_SAMPLES, page_pt)
            };
            let mut to = resample_norm(&contour, MORPH_SAMPLES, page_pt);
            // Align orientation for closed shapes so the morph never twists inside-out.
            let is_closed = !matches!(shape, RecognizedShape::Line { .. });
            if is_closed {
                align_closed_contour(&from, &mut to, page_pt);
            } else {
                let d_fwd = dist_sq(to_pt(from[0], page_pt), to_pt(to[0], page_pt))
                    + dist_sq(
                        to_pt(*from.last().unwrap(), page_pt),
                        to_pt(*to.last().unwrap(), page_pt),
                    );
                let d_rev = dist_sq(
                    to_pt(from[0], page_pt),
                    to_pt(*to.last().unwrap(), page_pt),
                ) + dist_sq(to_pt(*from.last().unwrap(), page_pt), to_pt(to[0], page_pt));
                if d_rev < d_fwd {
                    to.reverse();
                }
            }
            let morphed: Vec<NormPoint> = from
                .iter()
                .zip(to.iter())
                .map(|(&a, &b)| lerp_pt(a, b, t))
                .collect();
            vec![morphed]
        }
    }
}

/// Cyclically shift (and optionally reverse) a closed resampled contour `to` to minimize
/// distance to `from`, eliminating twisting during morph animation.
fn align_closed_contour(from: &[NormPoint], to: &mut Vec<NormPoint>, page_pt: (f32, f32)) {
    let n = from.len();
    if n < 4 || to.len() != n {
        return;
    }
    let m = n - 1; // unique points (last == first)
    let mut best_cost = f32::INFINITY;
    let mut best_shift = 0usize;
    let mut best_rev = false;
    for rev in [false, true] {
        for shift in (0..m).step_by(2) {
            let mut cost = 0.0_f32;
            for i in (0..m).step_by(4) {
                let j = if rev {
                    (m + shift - i) % m
                } else {
                    (i + shift) % m
                };
                cost += dist_sq(to_pt(from[i], page_pt), to_pt(to[j], page_pt));
            }
            if cost < best_cost {
                best_cost = cost;
                best_shift = shift;
                best_rev = rev;
            }
        }
    }
    let old = to.clone();
    for i in 0..m {
        let j = if best_rev {
            (m + best_shift - i) % m
        } else {
            (i + best_shift) % m
        };
        to[i] = old[j];
    }
    to[m] = to[0];
}

/// Recognize a pen stroke into a crisp geometric shape, or `None` for handwriting/scribbles.
pub fn recognize_shape(points: &[NormPoint], page_pt: (f32, f32)) -> Option<RecognizedShape> {
    if points.len() < 2 {
        return None;
    }
    let pts: Vec<[f32; 2]> = points.iter().map(|&p| to_pt(p, page_pt)).collect();
    let total_len = arc_length(&pts);
    if total_len < MIN_SHAPE_LEN_PT {
        return None;
    }
    let (bx0, by0, bx1, by1) = bounds(&pts);
    let diag = (bx1 - bx0).hypot(by1 - by0);
    if diag < 14.0 {
        return None;
    }
    let p0 = pts[0];
    let p1 = *pts.last().unwrap();
    let gap = dist(p0, p1);
    let closed = total_len >= 48.0
        && diag >= 18.0
        && gap <= (total_len * 0.22).max(18.0).min(diag * 0.42);

    if closed {
        recognize_closed(&pts, page_pt)
    } else {
        recognize_arrow(&pts, total_len, page_pt)
            .or_else(|| recognize_line(&pts, total_len, page_pt, true))
    }
}

/// Recognize a highlighter hold into a straight snapped line (fallback when no text is near).
pub fn recognize_highlighter_line(
    points: &[NormPoint],
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if points.len() < 2 {
        return None;
    }
    let start = points[0];
    let end = *points.last().unwrap();
    let chord = dist(to_pt(start, page_pt), to_pt(end, page_pt));
    if chord < 10.0 {
        return None;
    }
    let snapped_end = snap_line_endpoint(start, end, page_pt, false);
    Some(RecognizedShape::Line {
        start,
        end: snapped_end,
        allow_45_snap: false,
    })
}

fn bounds(pts: &[[f32; 2]]) -> (f32, f32, f32, f32) {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for &[x, y] in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    (x0, y0, x1, y1)
}

fn recognize_line(
    pts: &[[f32; 2]],
    total_len: f32,
    page_pt: (f32, f32),
    allow_45_snap: bool,
) -> Option<RecognizedShape> {
    let a = pts[0];
    let b = *pts.last().unwrap();
    let chord = dist(a, b);
    if chord < 14.0 {
        return None;
    }
    // Reject curves, S-shapes, letters, and back-and-forth scribbles.
    if total_len / chord > 1.12 {
        return None;
    }
    let max_dev = pts
        .iter()
        .map(|&p| point_seg_dist(p, a, b))
        .fold(0.0_f32, f32::max);
    let tol = (chord * 0.085).clamp(4.0, 20.0);
    if max_dev > tol {
        return None;
    }
    let start = from_pt(a, page_pt);
    let end = snap_line_endpoint(start, from_pt(b, page_pt), page_pt, allow_45_snap);
    Some(RecognizedShape::Line {
        start,
        end,
        allow_45_snap,
    })
}

/// Detect single-stroke arrows: straight shaft + V-barb (or single-barb hook) at end or start.
fn recognize_arrow(
    pts: &[[f32; 2]],
    total_len: f32,
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if pts.len() < 4 || total_len < 34.0 {
        return None;
    }
    // Try arrow head at the end of the stroke, then reversed (head at start).
    if let Some(a) = try_arrow_at_end(pts, total_len, page_pt) {
        return Some(a);
    }
    let mut rev = pts.to_vec();
    rev.reverse();
    try_arrow_at_end(&rev, total_len, page_pt)
}

fn try_arrow_at_end(
    pts: &[[f32; 2]],
    total_len: f32,
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    // Cumulative arc length from start.
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0_f32);
    for w in pts.windows(2) {
        cum.push(cum.last().unwrap() + dist(w[0], w[1]));
    }
    // Search for the FIRST sharp reversal corner after the straight shaft (after 35% of arc
    // length). In a single-stroke V-barb arrow (`shaft -> barb1 -> back to tip -> barb2`),
    // picking the local minimum of the *first* reversal cluster finds the true tip instead of
    // the 180° turnaround at the end of barb1.
    let search_from = total_len * 0.35;
    let mut first_cluster_start: Option<f32> = None;
    let mut best_tip_idx = None;
    let mut best_turn_cos = 1.0_f32;
    for i in 2..(pts.len() - 1) {
        if cum[i] < search_from {
            continue;
        }
        if let Some(cs) = first_cluster_start
            && cum[i] - cs > 14.0
        {
            break;
        }
        // Look ahead/behind slightly to resist single-sample jitter.
        let prev_idx = cum[..i]
            .iter()
            .rposition(|&c| cum[i] - c >= 10.0)
            .unwrap_or(0);
        let next_idx = (i + 1..pts.len())
            .find(|&j| cum[j] - cum[i] >= 8.0)
            .unwrap_or(pts.len() - 1);
        let v_in = sub(pts[i], pts[prev_idx]);
        let v_out = sub(pts[next_idx], pts[i]);
        let li = v_in[0].hypot(v_in[1]);
        let lo = v_out[0].hypot(v_out[1]);
        if li < 8.0 || lo < 6.0 {
            continue;
        }
        let cos_a = (dot(v_in, v_out) / (li * lo)).clamp(-1.0, 1.0);
        if cos_a <= -0.31 {
            if first_cluster_start.is_none() {
                first_cluster_start = Some(cum[i]);
            }
            if cos_a < best_turn_cos {
                best_turn_cos = cos_a;
                best_tip_idx = Some(i);
            }
        }
    }
    // Require a sharp reversal (>= ~108° change in direction, cos <= -0.31).
    let tip_idx = best_tip_idx.filter(|_| best_turn_cos <= -0.31)?;
    let tail = pts[0];
    let tip = pts[tip_idx];
    let shaft_len = dist(tail, tip);
    if shaft_len < 22.0 {
        return None;
    }
    let shaft_arc = cum[tip_idx];
    if shaft_arc / shaft_len > 1.13 {
        return None;
    }
    let shaft_tol = (shaft_len * 0.085).clamp(4.0, 18.0);
    if pts[..=tip_idx]
        .iter()
        .any(|&p| point_seg_dist(p, tail, tip) > shaft_tol)
    {
        return None;
    }

    // Validate the head section after the tip.
    let head_pts = &pts[tip_idx..];
    let head_arc = total_len - shaft_arc;
    if head_arc < 8.0 || head_arc > (shaft_len * 0.72).max(95.0) {
        return None;
    }
    // Measure distance from tip to farthest point in head, and angle back toward shaft.
    let dir_back = scale(sub(tail, tip), 1.0 / shaft_len);
    let max_head_r = head_pts
        .iter()
        .map(|&p| dist(tip, p))
        .fold(0.0_f32, f32::max);
    if max_head_r < 8.0 || max_head_r > (shaft_len * 0.55).max(80.0) {
        return None;
    }
    // First barb direction must sit within 12°..=66° of the reverse shaft vector.
    let first_far = head_pts
        .iter()
        .copied()
        .max_by(|&a, &b| dist_sq(tip, a).total_cmp(&dist_sq(tip, b)))?;
    let b1 = sub(first_far, tip);
    let b1_len = b1[0].hypot(b1[1]).max(1e-3);
    let cos_b1 = (dot(b1, dir_back) / b1_len).clamp(-1.0, 1.0);
    let ang_b1 = cos_b1.acos().to_degrees();
    if !(12.0..=66.0).contains(&ang_b1) {
        return None;
    }
    // If head continues past the first barb (classic continuous V-barb where user crosses
    // back over the tip to draw the second barb), verify the second side doesn't wander off
    // into a scribble or letter.
    let head_end = *head_pts.last().unwrap();
    if dist(head_end, first_far) > max_head_r * 0.5 {
        let b2 = sub(head_end, tip);
        let b2_len = b2[0].hypot(b2[1]).max(1e-3);
        let ang_b2 = (dot(b2, dir_back) / b2_len).clamp(-1.0, 1.0).acos().to_degrees();
        // Either it came back near the shaft/tip or formed the opposite barb.
        if b2_len > max_head_r * 1.45 || ang_b2 > 75.0 {
            return None;
        }
        // Reject loops that continue way past the tip on the same side as a cursive tail.
        let s1 = cross(dir_back, b1);
        let s2 = cross(dir_back, b2);
        if b2_len > max_head_r * 0.45 && s1 * s2 > 0.0 {
            return None;
        }
    }

    let tail_n = from_pt(tail, page_pt);
    let tip_n = snap_line_endpoint(tail_n, from_pt(tip, page_pt), page_pt, true);
    Some(RecognizedShape::Arrow {
        tail: tail_n,
        tip: tip_n,
    })
}

fn recognize_closed(raw_pts: &[[f32; 2]], page_pt: (f32, f32)) -> Option<RecognizedShape> {
    // Close explicitly and resample evenly so metrics are speed-independent.
    let mut closed = raw_pts.to_vec();
    if dist(closed[0], *closed.last().unwrap()) > 1.0 {
        closed.push(closed[0]);
    }
    let resampled = resample_polyline(&closed, 65);
    let ring = &resampled[..64];
    let perim = arc_length(&resampled);
    if perim < 48.0 {
        return None;
    }
    let area = signed_area(ring).abs();
    if area < 90.0 {
        return None;
    }
    // Isoperimetric quotient rejects figure-8s, scribbled loops, and flattened squiggles.
    let iq = (4.0 * PI * area) / (perim * perim);
    if iq < 0.28 {
        return None;
    }
    let center = centroid(ring);
    // Reject spirals / multi-loop scribbles that wrap around more than ~1.35 turns.
    if winding_revolutions(&resampled, center) > 1.35 {
        return None;
    }

    // Rotate seam to the point farthest from the centroid so RDP never splits a straight edge.
    let seam = ring
        .iter()
        .enumerate()
        .max_by(|&(_, &a), &(_, &b)| dist_sq(a, center).total_cmp(&dist_sq(b, center)))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let mut ordered = Vec::with_capacity(ring.len() + 1);
    for i in 0..ring.len() {
        ordered.push(ring[(seam + i) % ring.len()]);
    }
    ordered.push(ordered[0]);

    // Fit ellipse via PCA covariance (works for axis-aligned AND tilted circles/ellipses).
    let ellipse_fit = fit_ellipse_pca(ring, center, area);
    // Fit oriented bounding box from PCA axes.
    let obb_fit = fit_obb_pca(ring, center, area);

    // Simplify closed contour to extract crisp corners.
    let eps_pt = (perim * 0.032).clamp(4.5, 16.0);
    let corners = simplify_closed_corners(&ordered, eps_pt, page_pt);
    let k = corners.len();

    // 1. Triangle (3 clean corners, tight edge fit).
    if k == 3
        && let Some(tri) = try_triangle(&corners, ring, area, perim, page_pt)
    {
        return Some(tri);
    }

    // 2. Rectangle / Square (4 right-ish corners OR very high rectangularity vs ellipse error).
    if let Some((e_rms, e_max, e_fill, rx, ry, e_ang)) = ellipse_fit {
        let rect_fill = obb_fit.map(|o| o.fill).unwrap_or(0.0);
        // Check if corner analysis clearly found a diamond or quad/rect.
        if k == 4 {
            // Check upright diamond first (diagonals near H/V while edges are tilted) so a
            // symmetric diamond doesn't get swallowed as a 45°-rotated square.
            if let Some(diamond) = try_diamond(&corners, ring, area, perim, page_pt) {
                return Some(diamond);
            }
            if let Some(rect) = try_rect_from_corners(&corners, area, perim, page_pt) {
                return Some(rect);
            }
            if let Some(quad) = try_polygon(&corners, ring, area, perim, page_pt, true) {
                // Only emit diamond/quad if it's genuinely straight-edged (not a lumpy oval).
                let mean_edge_err = polygon_mean_edge_error(&corners, ring) / perim;
                if mean_edge_err < 0.024 && e_rms > 0.052 {
                    return Some(quad);
                }
            }
        }
        // High-confidence rectangle even if RDP kept a slightly rounded corner vertex (k == 4..=6).
        if k >= 4 && k <= 6 && rect_fill >= 0.87 && e_max >= 0.125 {
            if let Some(obb) = obb_fit
                && let Some(rect) = rect_from_obb(obb, raw_pts, page_pt)
            {
                return Some(rect);
            }
        }
        // Ellipse / Circle fit.
        if e_rms <= 0.105 && e_max <= 0.23 && (0.76..=1.22).contains(&e_fill) {
            return Some(make_ellipse(center, rx, ry, e_ang, raw_pts, page_pt));
        }
    }

    // 3. Clean 4-corner polygon (diamond / trapezoid) or 5-6 corner convex polygon.
    if (4..=6).contains(&k)
        && let Some(poly) = try_polygon(&corners, ring, area, perim, page_pt, k == 4)
    {
        return Some(poly);
    }

    // 4. Fallback ellipse check for slightly wobbly circles/ovals.
    if let Some((e_rms, e_max, e_fill, rx, ry, e_ang)) = ellipse_fit
        && e_rms <= 0.125
        && e_max <= 0.28
        && (0.72..=1.28).contains(&e_fill)
    {
        return Some(make_ellipse(center, rx, ry, e_ang, raw_pts, page_pt));
    }

    None
}

fn centroid(pts: &[[f32; 2]]) -> [f32; 2] {
    let n = pts.len().max(1) as f32;
    let mut sx = 0.0_f32;
    let mut sy = 0.0_f32;
    for &[x, y] in pts {
        sx += x;
        sy += y;
    }
    [sx / n, sy / n]
}

/// Simplify a closed ring (where `ordered.first() == ordered.last()`) into unique corner vertices.
fn simplify_closed_corners(
    ordered: &[[f32; 2]],
    eps_pt: f32,
    page_pt: (f32, f32),
) -> Vec<[f32; 2]> {
    let norm_in: Vec<NormPoint> = ordered.iter().map(|&p| from_pt(p, page_pt)).collect();
    let avg_scale = ((page_pt.0 + page_pt.1) * 0.5).max(1.0);
    let simple = simplify_rdp(&norm_in, eps_pt / avg_scale);
    let mut verts: Vec<[f32; 2]> = simple.iter().map(|&p| to_pt(p, page_pt)).collect();
    if verts.len() >= 2 && dist(*verts.first().unwrap(), *verts.last().unwrap()) < eps_pt * 1.4 {
        verts.pop();
    }
    // Remove nearly collinear vertices (turn angle < 22°).
    let mut changed = true;
    while changed && verts.len() > 3 {
        changed = false;
        let len = verts.len();
        for i in 0..len {
            let prev = verts[(i + len - 1) % len];
            let cur = verts[i];
            let next = verts[(i + 1) % len];
            let u = sub(prev, cur);
            let v = sub(next, cur);
            let lu = u[0].hypot(u[1]);
            let lv = v[0].hypot(v[1]);
            if lu < 4.0 || lv < 4.0 {
                verts.remove(i);
                changed = true;
                break;
            }
            let cos_int = (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0);
            if cos_int.acos().to_degrees() > 158.0 {
                verts.remove(i);
                changed = true;
                break;
            }
        }
    }
    verts
}

/// Returns `(rms_radial_error, max_radial_error, area_fill, rx, ry, angle)`.
fn fit_ellipse_pca(
    ring: &[[f32; 2]],
    center: [f32; 2],
    area: f32,
) -> Option<(f32, f32, f32, f32, f32, f32)> {
    let n = ring.len().max(1) as f32;
    let mut cxx = 0.0_f32;
    let mut cxy = 0.0_f32;
    let mut cyy = 0.0_f32;
    for &p in ring {
        let dx = p[0] - center[0];
        let dy = p[1] - center[1];
        cxx += dx * dx;
        cxy += dx * dy;
        cyy += dy * dy;
    }
    cxx /= n;
    cxy /= n;
    cyy /= n;
    let trace = cxx + cyy;
    let diff = cxx - cyy;
    let disc = (diff * diff + 4.0 * cxy * cxy).sqrt();
    let l1 = 0.5 * (trace + disc);
    let l2 = 0.5 * (trace - disc);
    if l1 <= 1.0 || l2 <= 1.0 {
        return None;
    }
    // For a uniformly sampled ellipse contour, E[x^2] = a^2 / 2, so a = sqrt(2 * lambda).
    let rx = (2.0 * l1).sqrt();
    let ry = (2.0 * l2).sqrt();
    if rx / ry > 5.0 {
        return None;
    }
    let angle = if cxy.abs() > 1e-4 {
        0.5 * (2.0 * cxy).atan2(diff)
    } else if cxx >= cyy {
        0.0
    } else {
        PI * 0.5
    };
    let (s, cs) = angle.sin_cos();
    let mut sq_err = 0.0_f32;
    let mut max_err = 0.0_f32;
    for &p in ring {
        let dx = p[0] - center[0];
        let dy = p[1] - center[1];
        let lx = dx * cs + dy * s;
        let ly = -dx * s + dy * cs;
        let norm_r = ((lx / rx).powi(2) + (ly / ry).powi(2)).sqrt();
        let err = (norm_r - 1.0).abs();
        sq_err += err * err;
        max_err = max_err.max(err);
    }
    let rms = (sq_err / n).sqrt();
    let fill = area / (PI * rx * ry).max(1.0);
    Some((rms, max_err, fill, rx, ry, angle))
}

#[derive(Clone, Copy)]
struct ObbFit {
    center: [f32; 2],
    half_w: f32,
    half_h: f32,
    angle: f32,
    fill: f32,
}

fn fit_obb_pca(ring: &[[f32; 2]], center: [f32; 2], area: f32) -> Option<ObbFit> {
    // Evaluate axis-aligned box first, then PCA-oriented box, keeping the tighter fill.
    let mut best: Option<ObbFit> = None;
    let mut try_angle = |angle: f32| {
        let (s, cs) = angle.sin_cos();
        let mut u0 = f32::INFINITY;
        let mut u1 = f32::NEG_INFINITY;
        let mut v0 = f32::INFINITY;
        let mut v1 = f32::NEG_INFINITY;
        for &p in ring {
            let d = sub(p, center);
            let u = d[0] * cs + d[1] * s;
            let v = -d[0] * s + d[1] * cs;
            u0 = u0.min(u);
            u1 = u1.max(u);
            v0 = v0.min(v);
            v1 = v1.max(v);
        }
        let w = (u1 - u0).max(1.0);
        let h = (v1 - v0).max(1.0);
        let fill = area / (w * h);
        let cu = (u0 + u1) * 0.5;
        let cv = (v0 + v1) * 0.5;
        let cx = center[0] + cu * cs - cv * s;
        let cy = center[1] + cu * s + cv * cs;
        if best.is_none_or(|b| fill > b.fill) {
            best = Some(ObbFit {
                center: [cx, cy],
                half_w: w * 0.5,
                half_h: h * 0.5,
                angle,
                fill,
            });
        }
    };
    try_angle(0.0);
    // Test a compact sweep of angles so rotated rectangles/squares lock tightly.
    for deg in (5..90).step_by(5) {
        try_angle((deg as f32).to_radians());
    }
    best
}

fn make_ellipse(
    center: [f32; 2],
    mut rx: f32,
    mut ry: f32,
    mut angle: f32,
    raw_pts: &[[f32; 2]],
    page_pt: (f32, f32),
) -> RecognizedShape {
    // Snap near-circular shapes cleanly to true circles.
    let ratio = (rx / ry.max(1e-3)).max(ry / rx.max(1e-3));
    if ratio <= 1.16 {
        let r = (rx + ry) * 0.5;
        rx = r;
        ry = r;
        angle = 0.0;
    } else {
        angle = snap_angle_step(angle, PI * 0.5, 8.0_f32.to_radians());
    }
    // Keep anchor at the bounding box corner opposite the hold point for natural resize.
    let last = *raw_pts.last().unwrap_or(&center);
    let (s, cs) = angle.sin_cos();
    let d = sub(last, center);
    let sx = if dot(d, [cs, s]) >= 0.0 { -1.0 } else { 1.0 };
    let sy = if dot(d, [-s, cs]) >= 0.0 { -1.0 } else { 1.0 };
    let anchor = add(
        center,
        add(
            [cs * rx * sx, s * rx * sx],
            [-s * ry * sy, cs * ry * sy],
        ),
    );
    RecognizedShape::Ellipse {
        center: from_pt(center, page_pt),
        rx_pt: rx,
        ry_pt: ry,
        angle,
        anchor: from_pt(anchor, page_pt),
    }
}

fn rect_from_obb(
    mut obb: ObbFit,
    raw_pts: &[[f32; 2]],
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if obb.half_w < 7.0 || obb.half_h < 7.0 {
        return None;
    }
    // Snap near-axis-aligned rectangles cleanly to 0°.
    let tol = 8.5_f32.to_radians();
    let snapped = snap_angle_step(obb.angle, PI * 0.5, tol);
    if (snapped - obb.angle).abs() < 1e-5 {
        // Angle wasn't close to H/V; keep obb.angle.
    } else {
        // Normalize angle to 0 when snapped to a right angle (swap half_w / half_h if odd).
        let turns = (snapped / (PI * 0.5)).round() as i32;
        if turns.rem_euclid(2) == 1 {
            std::mem::swap(&mut obb.half_w, &mut obb.half_h);
        }
        obb.angle = 0.0;
    }
    // Square snap when aspect ratio is close to 1:1.
    let ratio = (obb.half_w / obb.half_h).max(obb.half_h / obb.half_w);
    if ratio <= 1.17 {
        let side = (obb.half_w + obb.half_h) * 0.5;
        obb.half_w = side;
        obb.half_h = side;
    }
    let last = *raw_pts.last().unwrap_or(&obb.center);
    let (s, cs) = obb.angle.sin_cos();
    let d = sub(last, obb.center);
    let sx = if dot(d, [cs, s]) >= 0.0 { -1.0 } else { 1.0 };
    let sy = if dot(d, [-s, cs]) >= 0.0 { -1.0 } else { 1.0 };
    let anchor = add(
        obb.center,
        add(
            [cs * obb.half_w * sx, s * obb.half_w * sx],
            [-s * obb.half_h * sy, cs * obb.half_h * sy],
        ),
    );
    Some(RecognizedShape::Rect {
        center: from_pt(obb.center, page_pt),
        half_w_pt: obb.half_w,
        half_h_pt: obb.half_h,
        angle: obb.angle,
        anchor: from_pt(anchor, page_pt),
    })
}

fn try_rect_from_corners(
    corners: &[[f32; 2]],
    area: f32,
    perim: f32,
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if corners.len() != 4 || !is_convex(corners) {
        return None;
    }
    for i in 0..4 {
        let prev = corners[(i + 3) % 4];
        let cur = corners[i];
        let next = corners[(i + 1) % 4];
        let ang = interior_angle_deg(prev, cur, next);
        if !(64.0..=116.0).contains(&ang) {
            return None;
        }
    }
    let poly_area = signed_area(corners).abs();
    if poly_area < 90.0 || (area / poly_area) < 0.80 || (area / poly_area) > 1.22 {
        return None;
    }
    // Use dominant edge angle (or 0 if within 8.5° of horizontal/vertical).
    let edge = sub(corners[1], corners[0]);
    let mut angle = edge[1].atan2(edge[0]);
    angle = snap_angle_step(angle, PI * 0.5, 8.5_f32.to_radians());
    // Fold into [-PI/4, PI/4].
    while angle > PI * 0.25 {
        angle -= PI * 0.5;
    }
    while angle < -PI * 0.25 {
        angle += PI * 0.5;
    }
    if angle.abs() <= 8.5_f32.to_radians() {
        angle = 0.0;
    }
    let c = centroid(corners);
    let (s, cs) = angle.sin_cos();
    let mut u0 = f32::INFINITY;
    let mut u1 = f32::NEG_INFINITY;
    let mut v0 = f32::INFINITY;
    let mut v1 = f32::NEG_INFINITY;
    for &p in corners {
        let d = sub(p, c);
        let u = d[0] * cs + d[1] * s;
        let v = -d[0] * s + d[1] * cs;
        u0 = u0.min(u);
        u1 = u1.max(u);
        v0 = v0.min(v);
        v1 = v1.max(v);
    }
    let hw = (u1 - u0) * 0.5;
    let hh = (v1 - v0) * 0.5;
    if hw < 7.0 || hh < 7.0 || (hw + hh) * 4.0 < perim * 0.72 {
        return None;
    }
    let fill = poly_area / (hw * hh * 4.0).max(1.0);
    if fill < 0.80 {
        return None;
    }
    let obb = ObbFit {
        center: [
            c[0] + (u0 + u1) * 0.5 * cs - (v0 + v1) * 0.5 * s,
            c[1] + (u0 + u1) * 0.5 * s + (v0 + v1) * 0.5 * cs,
        ],
        half_w: hw,
        half_h: hh,
        angle,
        fill,
    };
    rect_from_obb(obb, corners, page_pt)
}

fn try_triangle(
    corners: &[[f32; 2]],
    ring: &[[f32; 2]],
    area: f32,
    perim: f32,
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if corners.len() != 3 {
        return None;
    }
    let tri_area = signed_area(corners).abs();
    if tri_area < 80.0 || (area / tri_area) < 0.78 || (area / tri_area) > 1.25 {
        return None;
    }
    for i in 0..3 {
        let a = corners[i];
        let b = corners[(i + 1) % 3];
        let side = dist(a, b);
        if side < perim * 0.14 {
            return None;
        }
        let ang = interior_angle_deg(corners[(i + 2) % 3], a, b);
        if !(18.0..=152.0).contains(&ang) {
            return None;
        }
    }
    let mean_err = polygon_mean_edge_error(corners, ring) / perim;
    if mean_err > 0.036 {
        return None;
    }
    // Gently level any nearly-horizontal or nearly-vertical side.
    let mut verts = corners.to_vec();
    for i in 0..3 {
        let j = (i + 1) % 3;
        let dx = verts[j][0] - verts[i][0];
        let dy = verts[j][1] - verts[i][1];
        if dy.abs() <= dx.abs() * 6.5_f32.to_radians().tan() {
            let avg_y = (verts[i][1] + verts[j][1]) * 0.5;
            verts[i][1] = avg_y;
            verts[j][1] = avg_y;
            break;
        } else if dx.abs() <= dy.abs() * 6.5_f32.to_radians().tan() {
            let avg_x = (verts[i][0] + verts[j][0]) * 0.5;
            verts[i][0] = avg_x;
            verts[j][0] = avg_x;
            break;
        }
    }
    Some(make_polygon(&verts, page_pt))
}

/// Recognize an upright diamond / rhombus whose diagonals are nearly horizontal and vertical
/// while its edges are clearly tilted (~25°..=65°).
fn try_diamond(
    corners: &[[f32; 2]],
    ring: &[[f32; 2]],
    area: f32,
    perim: f32,
    page_pt: (f32, f32),
) -> Option<RecognizedShape> {
    if corners.len() != 4 || !is_convex(corners) {
        return None;
    }
    let poly_area = signed_area(corners).abs();
    if poly_area < 90.0 || (area / poly_area) < 0.80 || (area / poly_area) > 1.22 {
        return None;
    }
    let mean_err = polygon_mean_edge_error(corners, ring) / perim;
    if mean_err > 0.032 {
        return None;
    }
    let d0 = sub(corners[2], corners[0]);
    let d1 = sub(corners[3], corners[1]);
    let near_hv = |v: [f32; 2]| {
        let a = v[1].atan2(v[0]).abs() % (PI * 0.5);
        a.min(PI * 0.5 - a) <= 10.0_f32.to_radians()
    };
    if !(near_hv(d0) && near_hv(d1)) {
        return None;
    }
    // Ensure diagonals are perpendicular (one horizontal, one vertical) and edges are tilted.
    let d0_horiz = d0[0].abs() > d0[1].abs();
    let d1_horiz = d1[0].abs() > d1[1].abs();
    if d0_horiz == d1_horiz {
        return None;
    }
    let edge = sub(corners[1], corners[0]);
    let e_ang = edge[1].atan2(edge[0]).abs() % (PI * 0.5);
    let e_tilt = e_ang.min(PI * 0.5 - e_ang).to_degrees();
    if e_tilt < 20.0 {
        return None;
    }
    let c = centroid(corners);
    let hw = d0[0].abs().max(d1[0].abs()) * 0.5;
    let hh = d0[1].abs().max(d1[1].abs()) * 0.5;
    if hw < 8.0 || hh < 8.0 {
        return None;
    }
    let verts = [
        [c[0], c[1] - hh],
        [c[0] + hw, c[1]],
        [c[0], c[1] + hh],
        [c[0] - hw, c[1]],
    ];
    Some(make_polygon(&verts, page_pt))
}

fn try_polygon(
    corners: &[[f32; 2]],
    ring: &[[f32; 2]],
    area: f32,
    perim: f32,
    page_pt: (f32, f32),
    check_diamond: bool,
) -> Option<RecognizedShape> {
    let n = corners.len();
    if n < 4 || n > 6 || !is_convex(corners) {
        return None;
    }
    let poly_area = signed_area(corners).abs();
    if poly_area < 90.0 || (area / poly_area) < 0.80 || (area / poly_area) > 1.22 {
        return None;
    }
    for i in 0..n {
        let prev = corners[(i + n - 1) % n];
        let cur = corners[i];
        let next = corners[(i + 1) % n];
        if dist(cur, next) < perim * 0.08 {
            return None;
        }
        let ang = interior_angle_deg(prev, cur, next);
        if !(28.0..=155.0).contains(&ang) {
            return None;
        }
    }
    let mean_err = polygon_mean_edge_error(corners, ring) / perim;
    if mean_err > 0.032 {
        return None;
    }
    let mut verts = corners.to_vec();
    // Symmetrize diamond / rhombus when diagonals are nearly H/V.
    if check_diamond && n == 4 {
        let d0 = sub(verts[2], verts[0]);
        let d1 = sub(verts[3], verts[1]);
        let a0 = d0[1].atan2(d0[0]).abs();
        let a1 = d1[1].atan2(d1[0]).abs();
        let near_hv = |a: f32| {
            let m = a % (PI * 0.5);
            m.min(PI * 0.5 - m) <= 12.0_f32.to_radians()
        };
        if near_hv(a0) && near_hv(a1) {
            let c = centroid(&verts);
            let hw = (d0[0].abs().max(d1[0].abs())) * 0.5;
            let hh = (d0[1].abs().max(d1[1].abs())) * 0.5;
            if hw >= 8.0 && hh >= 8.0 {
                verts = vec![
                    [c[0], c[1] - hh],
                    [c[0] + hw, c[1]],
                    [c[0], c[1] + hh],
                    [c[0] - hw, c[1]],
                ];
            }
        }
    }
    Some(make_polygon(&verts, page_pt))
}

fn make_polygon(verts: &[[f32; 2]], page_pt: (f32, f32)) -> RecognizedShape {
    let c = centroid(verts);
    let norm_v: Vec<NormPoint> = verts.iter().map(|&p| from_pt(p, page_pt)).collect();
    let handle = sub(*verts.last().unwrap_or(&[c[0] + 20.0, c[1]]), c);
    RecognizedShape::Polygon {
        center: from_pt(c, page_pt),
        base_vertices: norm_v.clone(),
        vertices: norm_v,
        base_handle_pt: handle,
    }
}

fn interior_angle_deg(prev: [f32; 2], cur: [f32; 2], next: [f32; 2]) -> f32 {
    let u = sub(prev, cur);
    let v = sub(next, cur);
    let lu = u[0].hypot(u[1]).max(1e-4);
    let lv = v[0].hypot(v[1]).max(1e-4);
    (dot(u, v) / (lu * lv)).clamp(-1.0, 1.0).acos().to_degrees()
}

fn is_convex(verts: &[[f32; 2]]) -> bool {
    let n = verts.len();
    if n < 3 {
        return false;
    }
    let mut sign = 0.0_f32;
    for i in 0..n {
        let a = verts[i];
        let b = verts[(i + 1) % n];
        let c = verts[(i + 2) % n];
        let z = cross(sub(b, a), sub(c, b));
        if z.abs() < 1e-3 {
            continue;
        }
        if sign == 0.0 {
            sign = z.signum();
        } else if z.signum() != sign {
            return false;
        }
    }
    sign != 0.0
}

fn polygon_mean_edge_error(verts: &[[f32; 2]], ring: &[[f32; 2]]) -> f32 {
    let n = verts.len();
    if n < 2 || ring.is_empty() {
        return f32::INFINITY;
    }
    let mut sum = 0.0_f32;
    for &p in ring {
        let mut best = f32::INFINITY;
        for i in 0..n {
            let d = point_seg_dist(p, verts[i], verts[(i + 1) % n]);
            best = best.min(d);
        }
        sum += best;
    }
    sum / ring.len() as f32
}

/// Snap a highlighter stroke to underlying PDF text lines/word spans.
///
/// Generous vertical tolerance catches slightly wavy drags over a line, and multi-line
/// sweeps pick up intermediate lines in reading order. Returns `None` when no text is
/// under/near the stroke so the caller can fall back to a snapped straight line.
pub fn snap_highlighter_to_text(
    points: &[NormPoint],
    brush_width_pt: f32,
    page_pt: (f32, f32),
    runs: &[PdfTextRun],
) -> Option<Box<[PdfRect]>> {
    if points.is_empty() || runs.is_empty() {
        return None;
    }
    let pw = page_pt.0.max(1.0);
    let ph = page_pt.1.max(1.0);
    let tol_y = ((brush_width_pt * 0.72).max(11.0)) / ph;
    let pad_x = 3.5 / pw;

    // Sample segment midpoints densely so fast strokes never skip over a middle line.
    let mut dense = Vec::with_capacity(points.len() * 2);
    dense.push(points[0]);
    for w in points.windows(2) {
        let d_pt = dist(to_pt(w[0], page_pt), to_pt(w[1], page_pt));
        let steps = ((d_pt / 6.0).ceil() as usize).clamp(1, 32);
        for s in 1..=steps {
            let t = s as f32 / steps as f32;
            dense.push(lerp_pt(w[0], w[1], t));
        }
    }

    let mut rects: Vec<PdfRect> = Vec::new();
    let mut hit_indices: Vec<usize> = Vec::new();

    for (idx, run) in runs.iter().enumerate() {
        let cy = run.rect.y + run.rect.h * 0.5;
        let band_half = (run.rect.h * 0.5).max(tol_y);
        let mut x0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        for &p in &dense {
            if (p.y - cy).abs() <= band_half
                && p.x >= run.rect.x - pad_x
                && p.x <= run.rect.x + run.rect.w + pad_x
            {
                x0 = x0.min(p.x);
                x1 = x1.max(p.x);
            }
        }
        if !x0.is_finite() {
            continue;
        }
        // Single-point tap or tiny wiggle grabs the touched word(s); longer sweeps lock
        // cleanly onto whole word boundaries across `[x0, x1]`.
        if let Some(r) = run.snap_span_rect(x0, x1, pad_x) {
            rects.push(r);
            hit_indices.push(idx);
        }
    }

    // For clean multi-line diagonal/vertical sweeps, also fill intermediate text lines
    // strictly inside the vertical span of the stroke so paragraphs highlight seamlessly.
    if hit_indices.len() >= 2 {
        let min_y = dense.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let max_y = dense.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        let first_cy = runs[hit_indices[0]].rect.y + runs[hit_indices[0]].rect.h * 0.5;
        let last_cy =
            runs[*hit_indices.last().unwrap()].rect.y + runs[*hit_indices.last().unwrap()].rect.h * 0.5;
        let span_y0 = min_y.min(first_cy).min(last_cy);
        let span_y1 = max_y.max(first_cy).max(last_cy);
        let p_start = points[0];
        let p_end = *points.last().unwrap();
        let (top_p, bot_p) = if p_start.y <= p_end.y {
            (p_start, p_end)
        } else {
            (p_end, p_start)
        };
        for (idx, run) in runs.iter().enumerate() {
            if hit_indices.contains(&idx) {
                continue;
            }
            let cy = run.rect.y + run.rect.h * 0.5;
            if cy <= span_y0 + 0.002 || cy >= span_y1 - 0.002 {
                continue;
            }
            // Only grab lines inside the same horizontal column band.
            let x_lo = run.rect.x - pad_x;
            let x_hi = run.rect.x + run.rect.w + pad_x;
            let span_x0 = dense.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
            let span_x1 = dense.iter().map(|p| p.x).fold(f32::NEG_INFINITY, f32::max);
            if span_x1 < x_lo || span_x0 > x_hi {
                continue;
            }
            let rx0 = if (cy - top_p.y).abs() < run.rect.h * 0.8 {
                top_p.x
            } else {
                run.rect.x
            };
            let rx1 = if (cy - bot_p.y).abs() < run.rect.h * 0.8 {
                bot_p.x
            } else {
                run.rect.x + run.rect.w
            };
            if let Some(r) = run.snap_span_rect(rx0.min(rx1), rx0.max(rx1), pad_x) {
                rects.push(r);
            }
        }
    }

    if rects.is_empty() {
        return None;
    }
    let merged = merge_line_rects(&rects);
    (!merged.is_empty()).then_some(merged)
}

/// Update a snapped highlighter text selection when the user continues dragging after snapping.
pub fn reshape_highlighter_text(
    origin_start: NormPoint,
    pointer: NormPoint,
    brush_width_pt: f32,
    page_pt: (f32, f32),
    runs: &[PdfTextRun],
) -> Option<Box<[PdfRect]>> {
    if runs.is_empty() {
        return None;
    }
    let pw = page_pt.0.max(1.0);
    let ph = page_pt.1.max(1.0);
    let tol_y = ((brush_width_pt * 0.72).max(11.0)) / ph;
    let pad_x = 3.5 / pw;
    let (top_p, bot_p) = if origin_start.y <= pointer.y {
        (origin_start, pointer)
    } else {
        (pointer, origin_start)
    };
    let same_line = (bot_p.y - top_p.y) <= tol_y * 1.4;
    let mut rects = Vec::new();
    for run in runs {
        let cy = run.rect.y + run.rect.h * 0.5;
        let band_half = (run.rect.h * 0.5).max(tol_y);
        if cy < top_p.y - band_half || cy > bot_p.y + band_half {
            continue;
        }
        let (x0, x1) = if same_line {
            (top_p.x.min(bot_p.x), top_p.x.max(bot_p.x))
        } else if (cy - top_p.y).abs() <= band_half {
            (top_p.x, run.rect.x + run.rect.w)
        } else if (cy - bot_p.y).abs() <= band_half {
            (run.rect.x, bot_p.x)
        } else {
            // Intermediate full line only inside the same text column as start/end.
            let col_lo = top_p.x.min(bot_p.x) - 0.15;
            let col_hi = top_p.x.max(bot_p.x) + 0.15;
            if run.rect.x + run.rect.w < col_lo || run.rect.x > col_hi {
                continue;
            }
            (run.rect.x, run.rect.x + run.rect.w)
        };
        if let Some(r) = run.snap_span_rect(x0, x1, pad_x) {
            rects.push(r);
        }
    }
    let merged = merge_line_rects(&rects);
    (!merged.is_empty()).then_some(merged)
}
