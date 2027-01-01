//! Standards-compliant PDF annotation persistence via `lopdf`.
//!
//! Writes `/Highlight`, `/Underline`, `/StrikeOut`, and `/Ink` annotations with
//! proper `/Rect`, `/QuadPoints` (ISO 32000-1 order), `/InkList`, `/C`, `/CA`,
//! `/BS`, `/F`, `/M`, `/NM`, `/P`, and `/AP /N` normal appearance Form XObjects
//! (including `/ExtGState` Multiply blend mode for highlights and FlateDecode via
//! `flate2` for large streams), so saved PDFs render identically in FileSmith,
//! Chrome, Preview, Acrobat, and Poppler.

use super::{
    AnnotColor, AnnotKind, Annotation, HIGHLIGHT_OPACITY, MarkupKind, NormPoint, PageBox,
    compute_bbox,
};
use crate::engine::Result;
use crate::pdf::{decode_pdf_string, inherited, pdf_page_rotation};
use crate::pdf_text::PdfRect;
use flate2::{Compression, write::ZlibEncoder};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// Format a `SystemTime` as an ISO 32000-1 UTC PDF date string (`D:YYYYMMDDHHmmSSZ`).
pub fn format_pdf_date(time: std::time::SystemTime) -> String {
    let secs = time
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Howard Hinnant's civil-from-days conversion (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!("D:{y:04}{m:02}{d:02}{hh:02}{mm:02}{ss:02}Z")
}

/// Current UTC timestamp formatted for PDF `/M` entries.
pub fn now_pdf_date() -> String {
    format_pdf_date(std::time::SystemTime::now())
}

fn read_opt_string(dict: &Dictionary, key: &[u8]) -> Option<String> {
    let s = decode_pdf_string(dict.get(key).ok()?);
    (!s.is_empty()).then_some(s)
}

fn encode_pdf_text_string(s: &str) -> Object {
    if s.is_ascii() {
        Object::string_literal(s)
    } else {
        // UTF-16BE with BOM (ISO 32000-1 §7.9.2.2) so non-ASCII notes/authors round-trip cleanly.
        let mut bytes = Vec::with_capacity(2 + s.len() * 2);
        bytes.extend_from_slice(&[0xFE, 0xFF]);
        for unit in s.encode_utf16() {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        Object::String(bytes, lopdf::StringFormat::Hexadecimal)
    }
}

/// PDF annotation flag bit: Print (ISO 32000-1 Table 165).
const ANNOT_FLAG_PRINT: i64 = 1 << 2;

/// Read the visible page box (`CropBox` falling back to `MediaBox`) and inherited `/Rotate`.
pub fn page_box(doc: &Document, page_id: ObjectId) -> PageBox {
    let num = |o: &Object| -> f64 {
        let r = doc.dereference(o).ok().map(|(_, v)| v).unwrap_or(o);
        match r {
            Object::Integer(i) => *i as f64,
            Object::Real(f) => *f as f64,
            _ => 0.0,
        }
    };
    let read_box = |key: &[u8]| -> Option<[f64; 4]> {
        let obj = inherited(doc, page_id, key)?;
        let resolved = doc.dereference(&obj).ok().map(|(_, v)| v).unwrap_or(&obj);
        let arr = resolved.as_array().ok()?;
        if arr.len() != 4 {
            return None;
        }
        let b = [num(&arr[0]), num(&arr[1]), num(&arr[2]), num(&arr[3])];
        if b.iter().all(|v| v.is_finite()) && (b[2] - b[0]).abs() > 1.0 && (b[3] - b[1]).abs() > 1.0
        {
            Some(b)
        } else {
            None
        }
    };
    let b = read_box(b"CropBox")
        .or_else(|| read_box(b"MediaBox"))
        .unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let rotate = pdf_page_rotation(doc, page_id);
    PageBox::new(b[0], b[1], b[2], b[3], rotate)
}

fn read_numbers(doc: &Document, obj: &Object) -> Vec<f64> {
    let resolved = doc.dereference(obj).ok().map(|(_, v)| v).unwrap_or(obj);
    let Ok(arr) = resolved.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let v = doc.dereference(item).ok().map(|(_, o)| o).unwrap_or(item);
            match v {
                Object::Integer(i) => Some(*i as f64),
                Object::Real(f) => Some(*f as f64),
                _ => None,
            }
        })
        .collect()
}

fn read_color(doc: &Document, dict: &Dictionary) -> AnnotColor {
    if let Ok(c) = dict.get(b"C") {
        let vals = read_numbers(doc, c);
        if vals.len() >= 3 {
            return AnnotColor::from_pdf_rgb([vals[0] as f32, vals[1] as f32, vals[2] as f32]);
        }
        if vals.len() == 1 {
            let g = vals[0] as f32;
            return AnnotColor::from_pdf_rgb([g, g, g]);
        }
    }
    AnnotColor::rgb(255, 235, 59)
}

fn read_opacity(doc: &Document, dict: &Dictionary, default: f32) -> f32 {
    if let Ok(ca) = dict.get(b"CA") {
        let r = doc.dereference(ca).ok().map(|(_, o)| o).unwrap_or(ca);
        let v = match r {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(f) => Some(*f as f32),
            _ => None,
        };
        if let Some(v) = v.filter(|v| v.is_finite()) {
            return v.clamp(0.05, 1.0);
        }
    }
    default
}

fn read_stroke_width(doc: &Document, dict: &Dictionary) -> f32 {
    if let Ok(bs) = dict.get(b"BS") {
        let bs_dict = match bs {
            Object::Reference(id) => doc.get_dictionary(*id).ok(),
            Object::Dictionary(d) => Some(d),
            _ => None,
        };
        if let Some(bs_dict) = bs_dict
            && let Ok(w) = bs_dict.get(b"W")
        {
            let r = doc.dereference(w).ok().map(|(_, o)| o).unwrap_or(w);
            let val = match r {
                Object::Integer(i) => Some(*i as f32),
                Object::Real(f) => Some(*f as f32),
                _ => None,
            };
            if let Some(v) = val.filter(|v| v.is_finite() && *v > 0.0) {
                return v.clamp(0.5, 64.0);
            }
        }
    }
    2.5
}

fn is_supported_markup_subtype(sub: &[u8]) -> bool {
    matches!(sub, b"Highlight" | b"Underline" | b"StrikeOut" | b"Ink")
}

/// Load existing `/Highlight`, `/Underline`, `/StrikeOut`, and `/Ink` annotations
/// from a PDF file, keyed by 0-based page slot (`page_num - 1`).
#[cfg(test)]
pub fn load_annotations(path: &Path) -> Result<BTreeMap<usize, Vec<Annotation>>> {
    let doc = crate::pdf::open(path)?;
    load_annotations_from_doc(&doc)
}

pub fn load_annotations_from_doc(doc: &Document) -> Result<BTreeMap<usize, Vec<Annotation>>> {
    let mut out: BTreeMap<usize, Vec<Annotation>> = BTreeMap::new();
    let mut next_id = 1u64;
    for (page_num, page_id) in doc.get_pages() {
        let Ok(page_dict) = doc.get_dictionary(page_id) else {
            continue;
        };
        let Ok(annots_obj) = page_dict.get(b"Annots") else {
            continue;
        };
        let resolved = doc
            .dereference(annots_obj)
            .ok()
            .map(|(_, o)| o)
            .unwrap_or(annots_obj);
        let Ok(annots_arr) = resolved.as_array() else {
            continue;
        };
        let pbox = page_box(doc, page_id);
        let (uw, uh) = pbox.upright_size();
        let page_slot = page_num.saturating_sub(1) as usize;

        for item in annots_arr {
            let (source_obj, dict) = match item {
                Object::Reference(id) => {
                    let Ok(d) = doc.get_dictionary(*id) else {
                        continue;
                    };
                    (Some(*id), d)
                }
                Object::Dictionary(d) => (None, d),
                _ => continue,
            };
            let Ok(subtype) = dict.get(b"Subtype").and_then(Object::as_name) else {
                continue;
            };
            if !is_supported_markup_subtype(subtype) {
                continue;
            }
            let color = read_color(doc, dict);
            let nm = dict
                .get(b"NM")
                .ok()
                .map(decode_pdf_string)
                .unwrap_or_default();
            let (kind, opacity) = match subtype {
                b"Highlight" | b"Underline" | b"StrikeOut" => {
                    let mk = match subtype {
                        b"Highlight" => MarkupKind::Highlight,
                        b"Underline" => MarkupKind::Underline,
                        _ => MarkupKind::StrikeOut,
                    };
                    let mut rects = Vec::new();
                    if let Ok(qp) = dict.get(b"QuadPoints") {
                        let vals = read_numbers(doc, qp);
                        for chunk in vals.chunks_exact(8) {
                            let arr: [f64; 8] = chunk.try_into().unwrap();
                            if let Some(r) = pbox.pdf_quad_to_rect(&arr) {
                                rects.push(r);
                            }
                        }
                    }
                    // Fallback to `/Rect` if `/QuadPoints` was omitted by another generator.
                    if rects.is_empty()
                        && let Ok(ro) = dict.get(b"Rect")
                    {
                        let vals = read_numbers(doc, ro);
                        if vals.len() == 4 && vals.iter().all(|v| v.is_finite()) {
                            let a = pbox.pdf_to_norm(vals[0], vals[1]);
                            let b = pbox.pdf_to_norm(vals[2], vals[3]);
                            let r = PdfRect::clamped(a.x, a.y, b.x, b.y);
                            if r.w > 0.0 || r.h > 0.0 {
                                rects.push(r);
                            }
                        }
                    }
                    if rects.is_empty() {
                        continue;
                    }
                    let default_op = if mk == MarkupKind::Highlight {
                        HIGHLIGHT_OPACITY
                    } else {
                        1.0
                    };
                    let opacity = read_opacity(doc, dict, default_op);
                    (
                        AnnotKind::Markup {
                            kind: mk,
                            rects: rects.into_boxed_slice(),
                        },
                        opacity,
                    )
                }
                b"Ink" => {
                    let Ok(ink_list) = dict.get(b"InkList") else {
                        continue;
                    };
                    let resolved_list = doc
                        .dereference(ink_list)
                        .ok()
                        .map(|(_, o)| o)
                        .unwrap_or(ink_list);
                    let Ok(strokes_arr) = resolved_list.as_array() else {
                        continue;
                    };
                    let mut strokes: Vec<Box<[NormPoint]>> = Vec::new();
                    for st_obj in strokes_arr {
                        let vals = read_numbers(doc, st_obj);
                        let pts: Box<[NormPoint]> = vals
                            .chunks_exact(2)
                            .filter(|c| c[0].is_finite() && c[1].is_finite())
                            .map(|c| pbox.pdf_to_norm(c[0], c[1]))
                            .collect();
                        if !pts.is_empty() {
                            strokes.push(pts);
                        }
                    }
                    if strokes.is_empty() {
                        continue;
                    }
                    let width_pt = read_stroke_width(doc, dict);
                    let opacity = read_opacity(doc, dict, 1.0);
                    let highlighter = opacity < 0.85
                        || dict
                            .get(b"Subj")
                            .ok()
                            .map(decode_pdf_string)
                            .is_some_and(|s| s.eq_ignore_ascii_case("Highlight"));
                    (
                        AnnotKind::Ink {
                            highlighter,
                            width_pt,
                            strokes: strokes.into_boxed_slice(),
                        },
                        opacity,
                    )
                }
                _ => continue,
            };
            let id = next_id;
            next_id += 1;
            let contents = read_opt_string(dict, b"Contents");
            let author = read_opt_string(dict, b"T");
            let modified = read_opt_string(dict, b"M");
            let bbox = compute_bbox(&kind, (uw as f32, uh as f32));
            out.entry(page_slot).or_default().push(Annotation {
                id,
                nm,
                source_obj,
                in_base_raster: true,
                color,
                opacity,
                kind,
                contents,
                author,
                modified,
                bbox,
            });
        }
    }
    Ok(out)
}

fn pdf_real(v: f64) -> Object {
    let clamped = if v.is_finite() { v } else { 0.0 };
    Object::Real(((clamped * 1000.0).round() / 1000.0) as f32)
}

fn build_annot_rect(pbox: PageBox, a: &Annotation) -> [f64; 4] {
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    let mut expand = |pt: [f64; 2]| {
        x0 = x0.min(pt[0]);
        y0 = y0.min(pt[1]);
        x1 = x1.max(pt[0]);
        y1 = y1.max(pt[1]);
    };
    let pad = match &a.kind {
        AnnotKind::Markup { rects, .. } => {
            for &r in rects.iter() {
                let q = pbox.rect_to_pdf_quad(r);
                for c in q.chunks_exact(2) {
                    expand([c[0], c[1]]);
                }
            }
            1.0
        }
        AnnotKind::Ink {
            strokes, width_pt, ..
        } => {
            for st in strokes.iter() {
                for &pt in st.iter() {
                    expand(pbox.norm_to_pdf(pt));
                }
            }
            (*width_pt as f64) * 0.5 + 1.0
        }
    };
    if !x0.is_finite() {
        return [0.0, 0.0, 1.0, 1.0];
    }
    [x0 - pad, y0 - pad, x1 + pad, y1 + pad]
}

fn build_appearance_stream(
    doc: &mut Document,
    pbox: PageBox,
    rect: [f64; 4],
    a: &Annotation,
) -> ObjectId {
    let [r, g, b] = a.color.to_pdf_rgb();
    let mut s = String::with_capacity(256);
    s.push_str("/G0 gs\n");
    let use_multiply = a.is_highlighter_layer();

    match &a.kind {
        AnnotKind::Markup {
            kind: MarkupKind::Highlight,
            rects,
        } => {
            let _ = writeln!(s, "{r:.3} {g:.3} {b:.3} rg");
            for &rc in rects.iter() {
                let q = pbox.rect_to_pdf_quad(rc);
                // q is [tl, tr, bl, br]; trace outline TL -> TR -> BR -> BL -> close.
                let _ = writeln!(
                    s,
                    "{:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l {:.2} {:.2} l h",
                    q[0], q[1], q[2], q[3], q[6], q[7], q[4], q[5]
                );
            }
            s.push_str("f\n");
        }
        AnnotKind::Markup {
            kind: kind @ (MarkupKind::Underline | MarkupKind::StrikeOut),
            rects,
        } => {
            let _ = writeln!(s, "{r:.3} {g:.3} {b:.3} RG 1 J");
            let (_, uh) = pbox.upright_size();
            for &rc in rects.iter() {
                let line_h_pt = (rc.h as f64 * uh).max(4.0);
                let w = (line_h_pt / 13.0).max(0.75);
                let ny = if *kind == MarkupKind::Underline {
                    (rc.y + rc.h * 0.90).min(1.0)
                } else {
                    rc.y + rc.h * 0.50
                };
                let p0 = pbox.norm_to_pdf(NormPoint::new(rc.x, ny));
                let p1 = pbox.norm_to_pdf(NormPoint::new(rc.x + rc.w, ny));
                let _ = writeln!(
                    s,
                    "{w:.2} w {:.2} {:.2} m {:.2} {:.2} l S",
                    p0[0], p0[1], p1[0], p1[1]
                );
            }
        }
        AnnotKind::Ink {
            strokes, width_pt, ..
        } => {
            let (uw, uh) = pbox.upright_size();
            let page_pt = (uw as f32, uh as f32);
            let _ = writeln!(s, "{r:.3} {g:.3} {b:.3} RG {:.2} w 1 J 1 j", width_pt);
            for st in strokes.iter().filter(|st| !st.is_empty()) {
                let first = pbox.norm_to_pdf(st[0]);
                let _ = writeln!(s, "{:.2} {:.2} m", first[0], first[1]);
                match st.len() {
                    1 => {
                        let _ = writeln!(s, "{:.2} {:.2} l", first[0], first[1]);
                    }
                    2 => {
                        let p1 = pbox.norm_to_pdf(st[1]);
                        let _ = writeln!(s, "{:.2} {:.2} l", p1[0], p1[1]);
                    }
                    _ if super::shape::is_sharp_polyline(st, page_pt) => {
                        // Emit exact straight line segments for crisp geometric shapes
                        // (rectangles, squares, triangles, diamonds, quads, polygons, barbs)
                        // so corners never get rounded into blobs at any PDF zoom level.
                        let closed = st[0].dist_sq(*st.last().unwrap()) < 1e-8;
                        let end = if closed { st.len() - 1 } else { st.len() };
                        for &pt in &st[1..end] {
                            let p = pbox.norm_to_pdf(pt);
                            let _ = writeln!(s, "{:.2} {:.2} l", p[0], p[1]);
                        }
                        if closed {
                            s.push_str("h\n");
                        }
                    }
                    _ => {
                        // Emit degree-elevated cubic Beziers matching the midpoint quadratic
                        // spline used in `raster.rs` for silky-smooth vector rendering at any zoom.
                        let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                        let mut prev_mid = mid(first, pbox.norm_to_pdf(st[1]));
                        let _ = writeln!(s, "{:.2} {:.2} l", prev_mid[0], prev_mid[1]);
                        for i in 1..(st.len() - 1) {
                            let ctrl = pbox.norm_to_pdf(st[i]);
                            let next_mid = mid(ctrl, pbox.norm_to_pdf(st[i + 1]));
                            let c1 = [
                                prev_mid[0] + (2.0 / 3.0) * (ctrl[0] - prev_mid[0]),
                                prev_mid[1] + (2.0 / 3.0) * (ctrl[1] - prev_mid[1]),
                            ];
                            let c2 = [
                                next_mid[0] + (2.0 / 3.0) * (ctrl[0] - next_mid[0]),
                                next_mid[1] + (2.0 / 3.0) * (ctrl[1] - next_mid[1]),
                            ];
                            let _ = writeln!(
                                s,
                                "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
                                c1[0], c1[1], c2[0], c2[1], next_mid[0], next_mid[1]
                            );
                            prev_mid = next_mid;
                        }
                        let last = pbox.norm_to_pdf(st[st.len() - 1]);
                        let _ = writeln!(s, "{:.2} {:.2} l", last[0], last[1]);
                    }
                }
            }
            s.push_str("S\n");
        }
    }

    let gs = if use_multiply {
        dictionary! {
            "Type" => "ExtGState",
            "BM" => "Multiply",
            "ca" => pdf_real(a.opacity as f64),
            "CA" => pdf_real(a.opacity as f64),
        }
    } else {
        dictionary! {
            "Type" => "ExtGState",
            "ca" => pdf_real(a.opacity as f64),
            "CA" => pdf_real(a.opacity as f64),
        }
    };
    let resources = dictionary! {
        "ExtGState" => dictionary! { "G0" => gs },
    };
    let raw = s.into_bytes();
    let (bytes, compressed) = if raw.len() > 512 {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        if enc.write_all(&raw).is_ok()
            && let Ok(out) = enc.finish()
        {
            (out, true)
        } else {
            (raw, false)
        }
    } else {
        (raw, false)
    };
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Form",
        "BBox" => vec![
            pdf_real(rect[0]),
            pdf_real(rect[1]),
            pdf_real(rect[2]),
            pdf_real(rect[3]),
        ],
        "Resources" => resources,
    };
    if compressed {
        dict.set("Filter", "FlateDecode");
    }
    doc.add_object(Stream::new(dict, bytes))
}

fn build_annot_dict(doc: &mut Document, page_id: ObjectId, pbox: PageBox, a: &Annotation) -> Dictionary {
    let rect = build_annot_rect(pbox, a);
    let [r, g, b] = a.color.to_pdf_rgb();
    let ap_id = build_appearance_stream(doc, pbox, rect, a);
    let subtype = match &a.kind {
        AnnotKind::Markup { kind, .. } => kind.as_subtype(),
        AnnotKind::Ink { .. } => b"Ink",
    };
    let nm = if a.nm.is_empty() {
        format!("filesmith-{}", a.id)
    } else {
        a.nm.clone()
    };
    let mut dict = dictionary! {
        "Type" => "Annot",
        "Subtype" => Object::Name(subtype.to_vec()),
        "Rect" => vec![
            pdf_real(rect[0]),
            pdf_real(rect[1]),
            pdf_real(rect[2]),
            pdf_real(rect[3]),
        ],
        "C" => vec![pdf_real(r as f64), pdf_real(g as f64), pdf_real(b as f64)],
        "CA" => pdf_real(a.opacity as f64),
        "F" => ANNOT_FLAG_PRINT,
        "P" => page_id,
        "NM" => Object::string_literal(nm),
        "M" => Object::string_literal(
            a.modified
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(now_pdf_date),
        ),
        "AP" => dictionary! { "N" => ap_id },
    };
    if let Some(contents) = a.contents.as_deref().filter(|s| !s.is_empty()) {
        dict.set("Contents", encode_pdf_text_string(contents));
    }
    if let Some(author) = a.author.as_deref().filter(|s| !s.is_empty()) {
        dict.set("T", encode_pdf_text_string(author));
    }
    match &a.kind {
        AnnotKind::Markup { rects, .. } => {
            let mut quads = Vec::with_capacity(rects.len() * 8);
            for &rc in rects.iter() {
                for v in pbox.rect_to_pdf_quad(rc) {
                    quads.push(pdf_real(v));
                }
            }
            dict.set("QuadPoints", quads);
        }
        AnnotKind::Ink {
            highlighter,
            width_pt,
            strokes,
        } => {
            let ink_list: Vec<Object> = strokes
                .iter()
                .filter(|st| !st.is_empty())
                .map(|st| {
                    let mut arr = Vec::with_capacity(st.len() * 2);
                    for &pt in st.iter() {
                        let p = pbox.norm_to_pdf(pt);
                        arr.push(pdf_real(p[0]));
                        arr.push(pdf_real(p[1]));
                    }
                    Object::Array(arr)
                })
                .collect();
            dict.set("InkList", ink_list);
            dict.set(
                "BS",
                dictionary! {
                    "W" => pdf_real(*width_pt as f64),
                    "S" => "S",
                },
            );
            if *highlighter {
                dict.set("Subj", Object::string_literal("Highlight"));
            }
        }
    }
    dict
}

fn read_page_annots_list(doc: &Document, page_id: ObjectId) -> Vec<Object> {
    let Ok(page_dict) = doc.get_dictionary(page_id) else {
        return Vec::new();
    };
    let Ok(annots_obj) = page_dict.get(b"Annots") else {
        return Vec::new();
    };
    let resolved = doc
        .dereference(annots_obj)
        .ok()
        .map(|(_, o)| o)
        .unwrap_or(annots_obj);
    resolved.as_array().cloned().unwrap_or_default()
}

/// Apply annotation updates into `doc` in memory:
/// - Preserves untouched foreign annotations (links, widgets, popups, notes, etc.)
/// - Removes any annotation id in `deleted_objs`
/// - Writes all non-`in_base_raster` annotations (or all surviving ones if `replace_all_markup` is true)
/// Returns a map from `Annotation::id` to the newly added PDF `ObjectId`.
pub fn write_annotations_to_doc(
    doc: &mut Document,
    pages_annots: &BTreeMap<usize, Vec<Annotation>>,
    deleted_objs: &HashSet<ObjectId>,
    replace_all_markup: bool,
) -> Result<HashMap<u64, ObjectId>> {
    let mut written = HashMap::new();
    let page_map = doc.get_pages();
    for (page_num, page_id) in page_map {
        let page_slot = page_num.saturating_sub(1) as usize;
        let new_list = pages_annots.get(&page_slot).map(Vec::as_slice).unwrap_or(&[]);
        let has_new = new_list.iter().any(|a| replace_all_markup || !a.in_base_raster);
        let existing = read_page_annots_list(doc, page_id);
        let mut modified = has_new;
        let mut kept: Vec<Object> = Vec::with_capacity(existing.len() + new_list.len());

        // Track object ids already present and kept verbatim (untouched in_base_raster).
        let surviving_base_objs: HashSet<ObjectId> = new_list
            .iter()
            .filter(|a| !replace_all_markup && a.in_base_raster)
            .filter_map(|a| a.source_obj)
            .collect();

        let mut dropped_objs: HashSet<ObjectId> = deleted_objs.clone();
        for item in &existing {
            if let Object::Reference(oid) = item {
                if deleted_objs.contains(oid) {
                    continue;
                }
                if replace_all_markup
                    && let Ok(d) = doc.get_dictionary(*oid)
                    && let Ok(sub) = d.get(b"Subtype").and_then(Object::as_name)
                    && is_supported_markup_subtype(sub)
                {
                    dropped_objs.insert(*oid);
                    continue;
                }
                if !surviving_base_objs.contains(oid)
                    && let Ok(d) = doc.get_dictionary(*oid)
                    && let Ok(sub) = d.get(b"Subtype").and_then(Object::as_name)
                    && is_supported_markup_subtype(sub)
                    && new_list.iter().any(|a| a.source_obj == Some(*oid))
                {
                    dropped_objs.insert(*oid);
                }
            }
        }

        for item in existing {
            if let Object::Reference(oid) = item {
                if dropped_objs.contains(&oid) {
                    modified = true;
                    continue;
                }
                // Drop orphaned /Popup annotations whose /Parent was deleted/replaced.
                if let Ok(d) = doc.get_dictionary(oid)
                    && d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Popup")
                    && d.get(b"Parent")
                        .and_then(Object::as_reference)
                        .is_ok_and(|parent| dropped_objs.contains(&parent))
                {
                    modified = true;
                    continue;
                }
            } else if replace_all_markup
                && let Object::Dictionary(ref d) = item
                && let Ok(sub) = d.get(b"Subtype").and_then(Object::as_name)
                && is_supported_markup_subtype(sub)
            {
                modified = true;
                continue;
            }
            kept.push(item);
        }

        if !modified {
            continue;
        }
        let pbox = page_box(doc, page_id);
        for a in new_list {
            if !replace_all_markup && a.in_base_raster {
                continue;
            }
            let dict = build_annot_dict(doc, page_id, pbox, a);
            let oid = doc.add_object(dict);
            written.insert(a.id, oid);
            kept.push(Object::Reference(oid));
        }

        if let Ok(page_dict) = doc.get_dictionary_mut(page_id) {
            if kept.is_empty() {
                page_dict.remove(b"Annots");
            } else {
                page_dict.set("Annots", Object::Array(kept));
            }
        }
    }
    Ok(written)
}

/// Reorder and/or delete pages inside a `lopdf::Document` to match `desired`
/// (`(orig_1based_page_num, extra_rot_delta)`). Preserves page dictionaries, contents,
/// resources, and annotations on every surviving page.
fn apply_page_order(doc: &mut Document, desired: &[(u32, u8)]) -> Result<bool> {
    if desired.is_empty() {
        return Err("Cannot save a PDF with zero pages".into());
    }
    let pages = doc.get_pages();
    let total = pages.len();
    let is_identity = desired.len() == total
        && desired
            .iter()
            .enumerate()
            .all(|(i, &(n, _))| n as usize == i + 1);
    if is_identity {
        return Ok(false);
    }
    let catalog = doc.catalog()?;
    let root_id = catalog.get(b"Pages")?.as_reference()?;
    let mut kids: Vec<Object> = Vec::with_capacity(desired.len());
    for &(orig_n, _) in desired {
        if let Some(&page_id) = pages.get(&orig_n) {
            // Materialize inherited /Pages attributes before flattening to root_id
            // so nested page trees never lose dimensions, resources, or rotation.
            let mut to_copy: Vec<(&[u8], Object)> = Vec::new();
            if let Ok(pd) = doc.get_dictionary(page_id) {
                for key in [b"MediaBox".as_slice(), b"CropBox", b"Resources", b"Rotate"] {
                    if !pd.has(key)
                        && let Some(val) = inherited(doc, page_id, key)
                    {
                        to_copy.push((key, val));
                    }
                }
            }
            if let Ok(pd) = doc.get_dictionary_mut(page_id) {
                for (key, val) in to_copy {
                    pd.set(key, val);
                }
                pd.set("Parent", Object::Reference(root_id));
            }
            kids.push(Object::Reference(page_id));
        }
    }
    if kids.is_empty() {
        return Err("No valid pages remain to save".into());
    }
    let count = kids.len() as i64;
    if let Ok(root) = doc.get_dictionary_mut(root_id) {
        root.set("Kids", Object::Array(kids));
        root.set("Count", Object::Integer(count));
    }
    Ok(true)
}

#[cfg(test)]
pub fn save_pdf_with_annotations(
    src: &Path,
    dest: &Path,
    pages_annots: &BTreeMap<usize, Vec<Annotation>>,
    deleted_objs: &HashSet<ObjectId>,
) -> Result<HashMap<u64, ObjectId>> {
    save_pdf_with_annotations_and_order(src, dest, pages_annots, deleted_objs, None)
}

/// Atomically save `src` with updated annotations (and optional page reorder/deletion)
/// to `dest` via a sibling temp file + rename.
/// Returns a map from `Annotation::id` to the PDF `ObjectId` written for each new/updated object.
pub fn save_pdf_with_annotations_and_order(
    src: &Path,
    dest: &Path,
    pages_annots: &BTreeMap<usize, Vec<Annotation>>,
    deleted_objs: &HashSet<ObjectId>,
    page_order: Option<&[(u32, u8)]>,
) -> Result<HashMap<u64, ObjectId>> {
    let mut doc = crate::pdf::open(src)?;
    let written = write_annotations_to_doc(&mut doc, pages_annots, deleted_objs, false)?;
    if let Some(order) = page_order {
        let _ = apply_page_order(&mut doc, order)?;
    }
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    doc.save_to(&mut tmp)?;
    tmp.flush()?;
    tmp.persist(dest).map_err(|e| Box::new(e.error) as Box<dyn std::error::Error + Send + Sync>)?;
    Ok(written)
}

/// Produce a temporary PDF copy with `deleted_objs` stripped from `/Annots` so Poppler
/// stops painting erased/recolored previously-saved annotations underneath our overlay.
pub fn write_clean_base_copy(
    src: &Path,
    dest: &Path,
    deleted_objs: &HashSet<ObjectId>,
) -> Result<()> {
    let mut doc = crate::pdf::open(src)?;
    let empty = BTreeMap::new();
    let _ = write_annotations_to_doc(&mut doc, &empty, deleted_objs, false)?;
    let mut file = std::fs::File::create(dest)?;
    doc.save_to(&mut file)?;
    file.flush()?;
    Ok(())
}
