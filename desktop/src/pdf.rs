pub(crate) mod links;
use crate::engine::*;
use lopdf::{Document, Object, ObjectId};
use std::collections::BTreeMap;
use std::path::Path;
#[derive(Clone, Debug, Default)]
pub struct PdfMeta {
    pub page_labels: Vec<String>,
    pub sizes: Vec<(f32, f32)>,
    pub title: String,
    pub author: String,
    pub creator: String,
    pub producer: String,
    pub version: String,
    pub page_size_label: String,
    pub outline: Vec<(usize, String, u32)>, // (depth, title, 1-indexed page)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub page_idx: usize,
    pub page_num: u32,
    pub snippet: String,
    pub page_range: std::ops::Range<usize>,
    pub run_idx: Option<usize>,
    pub rect: Option<crate::pdf_text::PdfRect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
}

pub const MAX_SEARCH_HITS: usize = 500;

pub(crate) fn open(path: &Path) -> Result<Document> {
    let doc = Document::load(path)?;
    if doc.is_encrypted() {
        return Err("This PDF requires a password".into());
    }
    Ok(doc)
}

/// Target edge length for crisp sidebar/quick-scroll previews (matches web app).
pub const PREVIEW_EDGE: u32 = 384;
/// Maximum full-resolution page pixel budget (~6 MP, matching web app's canvas limit).
pub const MAX_PAGE_PIXELS: f64 = 6_000_000.0;

/// Compute a crisp full-resolution render width (in pixels) for a PDF page.
pub fn target_render_width(ratio: f32, display_w: f32, scale_hint: f32) -> u32 {
    let r = ratio.clamp(0.25, 4.0) as f64;
    let desired = (display_w.max(1.0) * scale_hint.max(1.15)) as f64;
    let max_w = (MAX_PAGE_PIXELS * r).sqrt();
    (desired.min(max_w).round() as u32).clamp(400, 3200)
}

/// Bounded parallel renderer count matching available CPU cores.
pub fn render_workers() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    (cores / 2).clamp(2, 4)
}

fn pdf_box_dims(d: &Document, id: ObjectId, key: &[u8]) -> Option<(f64, f64)> {
    let num = |o: &Object| {
        let resolved = d.dereference(o).ok().map(|(_, v)| v).unwrap_or(o);
        match resolved {
            Object::Integer(i) => *i as f64,
            Object::Real(f) => *f as f64,
            _ => 0.0,
        }
    };
    let box_obj = inherited(d, id, key)?;
    let resolved = d
        .dereference(&box_obj)
        .ok()
        .map(|(_, v)| v)
        .unwrap_or(&box_obj);
    let arr = resolved.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let w = (num(&arr[2]) - num(&arr[0])).abs();
    let h = (num(&arr[3]) - num(&arr[1])).abs();
    if w > 1.0 && h > 1.0 {
        Some((w, h))
    } else {
        None
    }
}

pub(crate) fn pdf_page_rotation(d: &Document, id: ObjectId) -> i64 {
    inherited(d, id, b"Rotate")
        .and_then(|v| d.dereference(&v).ok().map(|(_, o)| o.clone()).or(Some(v)))
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360)
}

/// Keys in a PageLabels number tree are zero-based physical page offsets.
pub(crate) fn page_labels(doc: &Document, count: usize) -> Vec<String> {
    fn walk(
        doc: &Document,
        node: &Object,
        depth: usize,
        seen: &mut std::collections::HashSet<ObjectId>,
        ranges: &mut BTreeMap<usize, (String, u8, usize)>,
    ) {
        if depth > 32 || matches!(node, Object::Reference(id) if !seen.insert(*id)) {
            return;
        }
        let Some(dict) = deref_obj(doc, node).and_then(|v| v.as_dict().ok()) else {
            return;
        };
        let array = |key: &[u8]| deref_obj(doc, dict.get(key).ok()?)?.as_array().ok();
        if let Some(kids) = array(b"Kids") {
            for kid in kids {
                walk(doc, kid, depth + 1, seen, ranges);
            }
        }
        if let Some(nums) = array(b"Nums") {
            for pair in nums.chunks_exact(2) {
                let Some(start) = deref_obj(doc, &pair[0])
                    .and_then(|n| n.as_i64().ok())
                    .and_then(|n| usize::try_from(n).ok())
                else {
                    continue;
                };
                let Some(def) = deref_obj(doc, &pair[1]).and_then(|o| o.as_dict().ok()) else {
                    continue;
                };
                let get = |k: &[u8]| deref_obj(doc, def.get(k).ok()?);
                let prefix = get(b"P")
                    .map(decode_pdf_string)
                    .unwrap_or_default()
                    .chars()
                    .take(128)
                    .collect();
                let style = get(b"S")
                    .and_then(|s| s.as_name().ok())
                    .and_then(|v| v.first().copied())
                    .unwrap_or(0);
                let offset = get(b"St")
                    .and_then(|n| n.as_i64().ok())
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(1)
                    .max(1);
                ranges.insert(start, (prefix, style, offset));
            }
        }
    }
    let Ok(root) = doc.catalog().and_then(|c| c.get(b"PageLabels")) else {
        return Vec::new();
    };
    let mut ranges = BTreeMap::new();
    walk(doc, root, 0, &mut Default::default(), &mut ranges);
    (0..count)
        .map(|idx| {
            let Some((&start, (prefix, style, offset))) = ranges.range(..=idx).next_back() else {
                return String::new();
            };
            let n = offset.saturating_add(idx - start);
            let suffix = match style {
                b'D' => n.to_string(),
                b'r' | b'R' if n <= 39999 => {
                    let mut num = n;
                    let mut roman = String::new();
                    for (value, digits) in [
                        (1000, "M"),
                        (900, "CM"),
                        (500, "D"),
                        (400, "CD"),
                        (100, "C"),
                        (90, "XC"),
                        (50, "L"),
                        (40, "XL"),
                        (10, "X"),
                        (9, "IX"),
                        (5, "V"),
                        (4, "IV"),
                        (1, "I"),
                    ] {
                        while num >= value {
                            roman.push_str(digits);
                            num -= value;
                        }
                    }
                    if *style == b'r' {
                        roman.make_ascii_lowercase();
                    }
                    roman
                }
                // PDF uses A ... Z, AA ... ZZ, AAA ... (not spreadsheet columns).
                b'a' | b'A' if n <= 26 * 128 => char::from(*style + ((n - 1) % 26) as u8)
                    .to_string()
                    .repeat((n - 1) / 26 + 1),
                _ => String::new(),
            };
            format!("{prefix}{suffix}")
        })
        .collect()
}

/// Open, validate, and extract page list, aspect ratios, metadata in a single PDF parse.
pub fn inspect(path: &Path) -> Result<(Vec<(u32, u8)>, Vec<f32>, PdfMeta)> {
    let doc = open(path)?;
    let map = doc.get_pages();
    if map.is_empty() {
        return Err("No PDF pages".into());
    }
    let mut list = Vec::with_capacity(map.len());
    let mut ratios = Vec::with_capacity(map.len());
    let mut meta = PdfMeta::default();
    meta.version = doc.version.clone();
    meta.page_labels = page_labels(&doc, map.len());

    if let Ok(info_ref) = doc.trailer.get(b"Info").and_then(Object::as_reference) {
        if let Ok(info) = doc.get_dictionary(info_ref) {
            if let Ok(v) = info.get(b"Title") {
                meta.title = decode_pdf_string(v);
            }
            if let Ok(v) = info.get(b"Author") {
                meta.author = decode_pdf_string(v);
            }
            if let Ok(v) = info.get(b"Creator") {
                meta.creator = decode_pdf_string(v);
            }
            if let Ok(v) = info.get(b"Producer") {
                meta.producer = decode_pdf_string(v);
            }
        }
    }

    for (idx, (&n, &id)) in map.iter().enumerate() {
        let dims =
            pdf_box_dims(&doc, id, b"CropBox").or_else(|| pdf_box_dims(&doc, id, b"MediaBox"));
        let mut ratio = 8.5 / 11.0_f32;
        let mut size = (612., 792.);
        if let Some((mut w, mut h)) = dims {
            let rot = pdf_page_rotation(&doc, id);
            if rot == 90 || rot == 270 {
                std::mem::swap(&mut w, &mut h);
            }
            ratio = (w / h).clamp(0.25, 4.0) as f32;
            size = (w as f32, h as f32);
            if idx == 0 {
                let wi = w / 72.0;
                let hi = h / 72.0;
                let name = if (wi - 8.5).abs() < 0.15 && (hi - 11.0).abs() < 0.15 {
                    "Letter · "
                } else if (wi - 8.27).abs() < 0.15 && (hi - 11.69).abs() < 0.15 {
                    "A4 · "
                } else {
                    ""
                };
                meta.page_size_label = format!("{name}{wi:.1} × {hi:.1} in");
            }
        }
        list.push((n, 0));
        ratios.push(ratio);
        meta.sizes.push(size);
    }

    let page_map: BTreeMap<ObjectId, u32> = map.into_iter().map(|(n, id)| (id, n)).collect();
    if let Ok(catalog) = doc.catalog() {
        if let Ok(outlines_ref) = catalog.get(b"Outlines").and_then(Object::as_reference) {
            if let Ok(outlines) = doc.get_dictionary(outlines_ref) {
                if let Ok(first) = outlines.get(b"First").and_then(Object::as_reference) {
                    let mut visited = std::collections::HashSet::new();
                    walk_outlines(&doc, first, 0, &page_map, &mut meta.outline, &mut visited);
                }
            }
        }
    }
    Ok((list, ratios, meta))
}

#[cfg(test)]
pub fn pages_with_ratios(path: &Path) -> Result<(Vec<(u32, u8)>, Vec<f32>)> {
    let (list, ratios, _) = inspect(path)?;
    Ok((list, ratios))
}

#[cfg(test)]
pub fn pages(path: &Path) -> Result<Vec<(u32, u8)>> {
    Ok(pages_with_ratios(path)?.0)
}

/// ISO 32000-1 Table D.2 PDFDocEncoding mappings for 0x80..=0xA0.
const PDF_DOC_EXT: [char; 33] = [
    '\u{2022}', // 0x80 bullet
    '\u{2020}', // 0x81 dagger
    '\u{2021}', // 0x82 double dagger
    '\u{2026}', // 0x83 horizontal ellipsis
    '\u{2014}', // 0x84 em dash
    '\u{2013}', // 0x85 en dash
    '\u{0192}', // 0x86 f with hook
    '\u{2044}', // 0x87 fraction slash
    '\u{2039}', // 0x88 single left-pointing angle quote
    '\u{203A}', // 0x89 single right-pointing angle quote
    '\u{2212}', // 0x8A minus sign
    '\u{2030}', // 0x8B per mille sign
    '\u{201E}', // 0x8C double low-9 quote
    '\u{201C}', // 0x8D left double quote
    '\u{201D}', // 0x8E right double quote
    '\u{2018}', // 0x8F left single quote
    '\u{2019}', // 0x90 right single quote
    '\u{201A}', // 0x91 single low-9 quote
    '\u{2122}', // 0x92 trade mark sign
    '\u{FB01}', // 0x93 fi ligature
    '\u{FB02}', // 0x94 fl ligature
    '\u{0141}', // 0x95 L with stroke
    '\u{0152}', // 0x96 OE ligature
    '\u{0160}', // 0x97 S with caron
    '\u{0178}', // 0x98 Y with diaeresis
    '\u{017D}', // 0x99 Z with caron
    '\u{0131}', // 0x9A dotless i
    '\u{0142}', // 0x9B l with stroke
    '\u{0153}', // 0x9C oe ligature
    '\u{0161}', // 0x9D s with caron
    '\u{017E}', // 0x9E z with caron
    '\u{FFFD}', // 0x9F undefined
    '\u{20AC}', // 0xA0 euro sign
];

fn decode_pdf_doc_encoding(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        out.push(match b {
            0x80..=0xA0 => PDF_DOC_EXT[(b - 0x80) as usize],
            _ => b as char, // 0x00..=0x7F ASCII and 0xA1..=0xFF Latin-1 match PDFDocEncoding
        });
    }
    out
}

pub(crate) fn decode_pdf_string(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => {
            if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 4 {
                let u16s: Vec<u16> = bytes[2..]
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s).trim().to_string()
            } else {
                decode_pdf_doc_encoding(bytes)
                    .trim_matches('\0')
                    .trim()
                    .to_string()
            }
        }
        _ => String::new(),
    }
}

fn deref_obj<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    let mut cur = obj;
    for _ in 0..16 {
        match cur {
            Object::Reference(id) => cur = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

fn dest_from_direct<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a [Object]> {
    let resolved = deref_obj(doc, obj)?;
    if let Ok(arr) = resolved.as_array() {
        return Some(arr.as_slice());
    }
    if let Ok(dict) = resolved.as_dict() {
        if let Ok(inner) = dict.get(b"D") {
            return deref_obj(doc, inner)?.as_array().ok().map(Vec::as_slice);
        }
    }
    None
}

fn lookup_name_tree<'a>(
    doc: &'a Document,
    node_obj: &'a Object,
    target: &[u8],
    depth: usize,
    visited: &mut std::collections::HashSet<ObjectId>,
) -> Option<&'a Object> {
    if depth > 32 {
        return None;
    }
    if let Object::Reference(id) = node_obj {
        if !visited.insert(*id) {
            return None;
        }
    }
    let node = deref_obj(doc, node_obj)?.as_dict().ok()?;
    if let Ok(limits_obj) = node.get(b"Limits") {
        if let Some(limits) = deref_obj(doc, limits_obj).and_then(|o| o.as_array().ok()) {
            if limits.len() == 2 {
                let lo = deref_obj(doc, &limits[0]).and_then(|o| match o {
                    Object::String(b, _) | Object::Name(b) => Some(b.as_slice()),
                    _ => None,
                });
                let hi = deref_obj(doc, &limits[1]).and_then(|o| match o {
                    Object::String(b, _) | Object::Name(b) => Some(b.as_slice()),
                    _ => None,
                });
                if let (Some(lo), Some(hi)) = (lo, hi) {
                    if target < lo || target > hi {
                        return None;
                    }
                }
            }
        }
    }
    if let Ok(names_obj) = node.get(b"Names") {
        if let Some(arr) = deref_obj(doc, names_obj).and_then(|o| o.as_array().ok()) {
            for pair in arr.chunks_exact(2) {
                let key = deref_obj(doc, &pair[0]).and_then(|o| match o {
                    Object::String(b, _) | Object::Name(b) => Some(b.as_slice()),
                    _ => None,
                });
                if key == Some(target) {
                    return Some(&pair[1]);
                }
            }
        }
    }
    if let Ok(kids_obj) = node.get(b"Kids") {
        if let Some(kids) = deref_obj(doc, kids_obj).and_then(|o| o.as_array().ok()) {
            for kid in kids {
                if let Some(found) = lookup_name_tree(doc, kid, target, depth + 1, visited) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn resolve_named_dest<'a>(doc: &'a Document, name: &[u8]) -> Option<&'a Object> {
    let catalog = doc.catalog().ok()?;
    if let Ok(dests_obj) = catalog.get(b"Dests") {
        if let Some(dests_dict) = deref_obj(doc, dests_obj).and_then(|o| o.as_dict().ok()) {
            if let Ok(val) = dests_dict.get(name) {
                return Some(val);
            }
        }
    }
    if let Ok(names_obj) = catalog.get(b"Names") {
        if let Some(names_dict) = deref_obj(doc, names_obj).and_then(|o| o.as_dict().ok()) {
            if let Ok(dests_tree) = names_dict.get(b"Dests") {
                let mut visited = std::collections::HashSet::new();
                if let Some(val) = lookup_name_tree(doc, dests_tree, name, 0, &mut visited) {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn resolve_dest_page(
    doc: &Document,
    dest: &Object,
    page_map: &BTreeMap<ObjectId, u32>,
) -> Option<u32> {
    let obj = deref_obj(doc, dest)?;
    let arr = if let Some(direct) = dest_from_direct(doc, obj) {
        Some(direct)
    } else {
        match obj {
            Object::Name(bytes) | Object::String(bytes, _) => {
                let target = resolve_named_dest(doc, bytes)?;
                dest_from_direct(doc, target)
            }
            _ => None,
        }
    }?;
    let first = arr.first()?;
    if let Ok(pid) = first.as_reference() {
        return page_map.get(&pid).copied();
    }
    if let Ok(idx) = first.as_i64() {
        return u32::try_from(idx).ok()?.checked_add(1);
    }
    None
}

fn walk_outlines(
    doc: &Document,
    mut item_id: ObjectId,
    depth: usize,
    page_map: &BTreeMap<ObjectId, u32>,
    out: &mut Vec<(usize, String, u32)>,
    visited: &mut std::collections::HashSet<ObjectId>,
) {
    if depth > 12 || out.len() >= 2000 {
        return;
    }
    for _ in 0..1000 {
        if !visited.insert(item_id) {
            break;
        }
        let Ok(dict) = doc.get_dictionary(item_id) else {
            break;
        };
        let title = dict
            .get(b"Title")
            .ok()
            .map(decode_pdf_string)
            .unwrap_or_default();
        let mut target_page = None;
        if let Ok(dest) = dict.get(b"Dest") {
            target_page = resolve_dest_page(doc, dest, page_map);
        } else if let Ok(action) = dict.get(b"A") {
            let ad = match action {
                Object::Reference(id) => doc.get_dictionary(*id).ok(),
                Object::Dictionary(d) => Some(d),
                _ => None,
            };
            if let Some(ad) = ad {
                if let Ok(dest) = ad.get(b"D") {
                    target_page = resolve_dest_page(doc, dest, page_map);
                }
            }
        }
        if !title.is_empty() {
            out.push((depth, title, target_page.unwrap_or(1)));
        }
        if let Ok(first) = dict.get(b"First").and_then(Object::as_reference) {
            walk_outlines(doc, first, depth + 1, page_map, out, visited);
        }
        match dict.get(b"Next").and_then(Object::as_reference) {
            Ok(next) => item_id = next,
            Err(_) => break,
        }
    }
}

#[cfg(test)]
pub fn metadata(path: &Path) -> PdfMeta {
    inspect(path).map(|(_, _, m)| m).unwrap_or_default()
}

/// Fast raw PPM (P6) / PGM (P5) decoder to avoid PNG encode/decode overhead on every page.
fn decode_ppm(bytes: &[u8]) -> Option<image::DynamicImage> {
    if bytes.len() < 9 || bytes[0] != b'P' {
        return None;
    }
    let kind = bytes[1];
    if kind != b'6' && kind != b'5' {
        return None;
    }
    let mut i = 2;
    let mut tokens = [0u32; 3];
    let mut got = 0;
    while got < 3 {
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
            } else if b == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
        tokens[got] = std::str::from_utf8(&bytes[start..i]).ok()?.parse().ok()?;
        got += 1;
    }
    if i >= bytes.len() || !bytes[i].is_ascii_whitespace() {
        return None;
    }
    i += 1;
    let (w, h, maxval) = (tokens[0], tokens[1], tokens[2]);
    if w == 0 || h == 0 || maxval != 255 {
        return None;
    }
    let pixels = (w as usize).checked_mul(h as usize)?;
    if kind == b'6' {
        let need = pixels.checked_mul(3)?;
        let data = bytes.get(i..i.checked_add(need)?)?;
        let mut rgba = Vec::with_capacity(pixels.checked_mul(4)?);
        for rgb in data.chunks_exact(3) {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        image::RgbaImage::from_raw(w, h, rgba).map(image::DynamicImage::ImageRgba8)
    } else {
        let data = bytes.get(i..i.checked_add(pixels)?)?;
        let mut rgba = Vec::with_capacity(pixels.checked_mul(4)?);
        for &g in data {
            rgba.extend_from_slice(&[g, g, g, 255]);
        }
        image::RgbaImage::from_raw(w, h, rgba).map(image::DynamicImage::ImageRgba8)
    }
}

pub(crate) fn decode_raster(bytes: Vec<u8>) -> Result<image::DynamicImage> {
    if let Some(im) = decode_ppm(&bytes) {
        return Ok(im);
    }
    decode_bytes(bytes)
}

/// Render a PDF page scaled to fit within `size × size` pixels (used for thumbnails).
pub fn render(path: &Path, (n, r): (u32, u8), size: u32) -> Result<image::DynamicImage> {
    let bytes = run(command("pdftoppm")
        .args([
            "-singlefile",
            "-cropbox",
            "-scale-to",
            &size.to_string(),
            "-f",
            &n.to_string(),
            "-l",
            &n.to_string(),
        ])
        .arg(path))?;
    Ok(crate::images::rotate(decode_raster(bytes)?, r))
}

/// Render a PDF page targeting an exact displayed pixel width (post-rotation) via fast raw PPM.
pub fn render_width(path: &Path, (n, r): (u32, u8), target_w: u32) -> Result<image::DynamicImage> {
    let target = target_w.clamp(200, 3600).to_string();
    let (sx, sy) = if r % 2 == 1 {
        ("-1", target.as_str())
    } else {
        (target.as_str(), "-1")
    };
    let bytes = run(command("pdftoppm")
        .args([
            "-singlefile",
            "-cropbox",
            "-scale-to-x",
            sx,
            "-scale-to-y",
            sy,
            "-f",
            &n.to_string(),
            "-l",
            &n.to_string(),
        ])
        .arg(path))?;
    Ok(crate::images::rotate(decode_raster(bytes)?, r))
}

pub fn extract_text_pages(path: &Path) -> Vec<String> {
    let Ok(bytes) = run(command("pdftotext").arg("-layout").arg(path).arg("-")) else {
        return Vec::new();
    };
    let full = String::from_utf8_lossy(&bytes);
    let mut pages: Vec<String> = full.split('\x0c').map(|s| s.to_string()).collect();
    if pages.last().is_some_and(|p| p.trim().is_empty()) {
        pages.pop();
    }
    pages
}

pub(crate) fn fold_with_orig_offsets(text: &str) -> (String, Vec<usize>) {
    // Fold char-by-char and record the original byte index for every folded byte so Unicode
    // case-folding expansions (like 'İ' -> "i\u{307}") can never panic when slicing `text`.
    let mut folded = String::with_capacity(text.len());
    let mut orig_byte_for_folded = Vec::with_capacity(text.len() + 1);
    for (bi, ch) in text.char_indices() {
        for lc in ch.to_lowercase() {
            let len = lc.len_utf8();
            for _ in 0..len {
                orig_byte_for_folded.push(bi);
            }
            folded.push(lc);
        }
    }
    orig_byte_for_folded.push(text.len());
    (folded, orig_byte_for_folded)
}

fn build_snippet(text: &str, abs_orig: usize, end_orig: usize) -> String {
    let snip_start = text[..abs_orig]
        .char_indices()
        .rev()
        .nth(24)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let snip_end = text[end_orig..]
        .char_indices()
        .nth(36)
        .map(|(i, _)| end_orig + i)
        .unwrap_or(text.len());
    let start = if snip_start > 0 {
        text[snip_start..abs_orig]
            .find(char::is_whitespace)
            .map_or(snip_start, |n| snip_start + n)
    } else {
        0
    };
    let end = if snip_end < text.len() {
        text[end_orig..snip_end]
            .rfind(char::is_whitespace)
            .map_or(snip_end, |n| end_orig + n)
    } else {
        snip_end
    };
    let words = text[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        words,
        if end < text.len() { "…" } else { "" }
    )
}

fn collect_text_matches(
    text: &str,
    q: &str,
    page_idx: usize,
    run_idx: Option<usize>,
    page_offset: usize,
    run: Option<&crate::pdf_text::PdfTextRun>,
    hits: &mut Vec<SearchHit>,
) -> bool {
    let (folded, orig_byte_for_folded) = fold_with_orig_offsets(text);
    let mut start = 0;
    while let Some(pos) = folded[start..].find(q) {
        if hits.len() >= MAX_SEARCH_HITS {
            return true;
        }
        let abs_folded = start + pos;
        let end_folded = (abs_folded + q.len()).min(folded.len());
        let abs_orig = orig_byte_for_folded.get(abs_folded).copied().unwrap_or(0);
        let last = orig_byte_for_folded[end_folded - 1];
        let end_orig = last + text[last..].chars().next().unwrap().len_utf8();
        hits.push(SearchHit {
            page_idx,
            page_num: page_idx as u32 + 1,
            snippet: build_snippet(text, abs_orig, end_orig),
            run_idx,
            page_range: page_offset + abs_orig..page_offset + end_orig,
            rect: run.map(|r| r.match_rect(abs_orig, end_orig)),
        });
        start = end_folded.max(abs_folded + 1);
    }
    false
}

/// Search PDF text runs (preferred, with exact bounding boxes for highlights and scrolling),
/// falling back to `page_texts` only when a page has no extracted runs and no redact/replace
/// edits that could otherwise leak obscured snippets.
pub fn search_document(
    page_runs: &[Vec<crate::pdf_text::PdfTextRun>],
    page_texts: &[String],
    page_order: &[(u32, u8)],
    query: &str,
) -> SearchResults {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return SearchResults::default();
    }
    let mut hits = Vec::new();
    for (idx, &(orig_n, _)) in page_order.iter().enumerate() {
        let page_slot = orig_n.saturating_sub(1) as usize;
        if let Some(runs) = page_runs.get(page_slot).filter(|r| !r.is_empty()) {
            // The reflow index joins runs with one newline, preserving UTF-8 byte offsets.
            let mut offset = 0;
            for (ri, run) in runs.iter().enumerate() {
                if collect_text_matches(&run.text, &q, idx, Some(ri), offset, Some(run), &mut hits)
                {
                    return SearchResults {
                        hits,
                        truncated: true,
                    };
                }
                offset += run.text.len() + 1;
            }
        } else {
            if let Some(text) = page_texts.get(page_slot) {
                if collect_text_matches(text, &q, idx, None, 0, None, &mut hits) {
                    return SearchResults {
                        hits,
                        truncated: true,
                    };
                }
            }
        }
    }
    SearchResults {
        hits,
        truncated: false,
    }
}

pub(crate) fn inherited(d: &Document, mut id: ObjectId, key: &[u8]) -> Option<Object> {
    for _ in 0..128 {
        let page = d.get_dictionary(id).ok()?;
        if let Ok(value) = page.get(key) {
            return Some(value.clone());
        }
        id = page.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_decoder_handles_p6_p5_and_comments() {
        let p6 = b"P6\n# generated\n2 1\n255\n\xff\x00\x00\x00\xff\x00";
        let im = decode_ppm(p6).unwrap().into_rgba8();
        assert_eq!(im.dimensions(), (2, 1));
        assert_eq!(*im.get_pixel(0, 0), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*im.get_pixel(1, 0), image::Rgba([0, 255, 0, 255]));

        let p5 = b"P5\n2 1\n255\n\x10\x80";
        let gim = decode_ppm(p5).unwrap().into_rgba8();
        assert_eq!(*gim.get_pixel(0, 0), image::Rgba([16, 16, 16, 255]));
        assert_eq!(*gim.get_pixel(1, 0), image::Rgba([128, 128, 128, 255]));
    }

    #[test]
    fn target_render_width_respects_hi_dpi_and_pixel_cap() {
        let letter_w = target_render_width(8.5 / 11.0, 1660.0, 1.5);
        assert!(letter_w >= 2000 && letter_w <= 2250, "got {letter_w}");
        let land_w = target_render_width(16.0 / 9.0, 1660.0, 1.5);
        assert!(land_w >= 2400 && land_w <= 3200, "got {land_w}");
    }

    #[test]
    fn search_bounds_distinguish_repeated_words_and_span_phrases() {
        let runs = crate::pdf_text::parse_bbox_xml(br#"<page width="100" height="200"><line xMin="5" xMax="90" yMin="10" yMax="20">
          <word xMin="5" xMax="25">Lake</word><word xMin="30" xMax="45">and</word><word xMin="50" xMax="90">lake</word>
        </line></page>"#);
        let result = search_document(&runs, &[], &[(1, 0)], "lake");
        assert_eq!(result.hits.len(), 2);
        assert_eq!(result.hits[0].rect.unwrap().x, 0.05);
        assert_eq!(result.hits[1].rect.unwrap().x, 0.5);
        let phrase = search_document(&runs, &[], &[(1, 0)], "and lake");
        let rect = phrase.hits[0].rect.unwrap();
        assert_eq!(rect.x, 0.3);
        assert!((rect.w - 0.6).abs() < 0.001);
    }
    #[test]
    fn sample_pdf_viewer_metadata_search() {
        let sample = resolve_sample("scan-pack.pdf").unwrap();
        let list = pages(&sample).unwrap();
        assert!(!list.is_empty());

        let meta = metadata(&sample);
        assert!(!meta.page_size_label.is_empty());

        let texts = extract_text_pages(&sample);
        let runs = crate::pdf_text::extract_text_runs(&sample);
        let hits = search_document(&runs, &texts, &list, "Form");
        assert!(!hits.hits.is_empty());
        assert!(hits.hits[0].rect.is_some());
    }
    #[test]
    fn search_document_tracks_truncation_and_unicode_folding() {
        let mut text = String::new();
        for _ in 0..MAX_SEARCH_HITS {
            text.push_str("needle ");
        }
        let order = vec![(1, 0)];
        let exact = search_document(&[], &[text.clone()], &order, "needle");
        assert_eq!(exact.hits.len(), MAX_SEARCH_HITS);
        assert!(!exact.truncated);

        text.push_str("needle");
        let over = search_document(&[], &[text], &order, "needle");
        assert_eq!(over.hits.len(), MAX_SEARCH_HITS);
        assert!(over.truncated);

        // Turkish dotted capital I expansion must not panic while slicing snippets.
        let uni = vec!["İstanbul needle İSTANBUL".to_string()];
        let uhits = search_document(&[], &uni, &order, "needle");
        assert_eq!(uhits.hits.len(), 1);
        assert!(uhits.hits[0].snippet.contains("needle"));
    }

    #[test]
    fn decode_pdf_string_handles_pdfdoc_encoding_and_utf16be() {
        let raw = Object::String(
            b"\x8DCh\xE9\x8E \x84 \x8Fnote\x90 \x80 \xA05\x83 \x81 \xFC".to_vec(),
            lopdf::StringFormat::Literal,
        );
        assert_eq!(decode_pdf_string(&raw), "\u{201C}Ch\u{00E9}\u{201D} \u{2014} \u{2018}note\u{2019} \u{2022} \u{20AC}5\u{2026} \u{2020} \u{00FC}");

        let utf16 = Object::String(
            vec![0xFE, 0xFF, 0x00, b'O', 0x00, b'K'],
            lopdf::StringFormat::Hexadecimal,
        );
        assert_eq!(decode_pdf_string(&utf16), "OK");
    }

    #[test]
    fn nested_page_labels_and_start_offsets() {
        use lopdf::dictionary;
        let mut doc = Document::new();
        let leaf = doc.add_object(dictionary! { "Nums" => vec![
            0.into(), dictionary!{"S"=>"r","St"=>4}.into(),
            2.into(), dictionary!{"P"=>Object::string_literal("App-"),"S"=>"A","St"=>26}.into(),
            5.into(), dictionary!{"S"=>"D","St"=>9}.into(),
            6.into(), dictionary!{"P"=>Object::string_literal("Back")}.into(),
        ]});
        let tree = doc.add_object(dictionary! {"Kids"=>vec![leaf.into()]});
        let root = doc.add_object(dictionary! {"PageLabels"=>tree});
        doc.trailer.set("Root", root);
        assert_eq!(
            page_labels(&doc, 7),
            ["iv", "v", "App-Z", "App-AA", "App-BB", "9", "Back"]
        );
    }

    #[test]
    fn resolve_dest_page_supports_named_dests_dict_and_name_tree() {
        use lopdf::dictionary;

        let mut doc = Document::with_version("1.7");
        let p1 = doc.add_object(dictionary! { "Type" => "Page" });
        let p2 = doc.add_object(dictionary! { "Type" => "Page" });
        let p3 = doc.add_object(dictionary! { "Type" => "Page" });

        let kid_a = doc.add_object(dictionary! {
            "Limits" => vec![
                Object::String(b"a".to_vec(), lopdf::StringFormat::Literal),
                Object::String(b"m".to_vec(), lopdf::StringFormat::Literal),
            ],
            "Names" => vec![
                Object::String(b"ch2".to_vec(), lopdf::StringFormat::Literal),
                Object::Dictionary(dictionary! {
                    "D" => vec![Object::Reference(p2), Object::Name(b"Fit".to_vec())],
                }),
            ],
        });
        let kid_b = doc.add_object(dictionary! {
            "Limits" => vec![
                Object::String(b"n".to_vec(), lopdf::StringFormat::Literal),
                Object::String(b"z".to_vec(), lopdf::StringFormat::Literal),
            ],
            "Names" => vec![
                Object::String(b"sec3".to_vec(), lopdf::StringFormat::Literal),
                Object::Array(vec![Object::Reference(p3), Object::Name(b"Fit".to_vec())]),
            ],
        });
        // Add a self-cycle to verify cycle guard terminates cleanly.
        let cycle_id = doc.new_object_id();
        doc.objects.insert(
            cycle_id,
            dictionary! { "Kids" => vec![Object::Reference(cycle_id)] }.into(),
        );
        let dests_tree = doc.add_object(dictionary! {
            "Kids" => vec![
                Object::Reference(cycle_id),
                Object::Reference(kid_a),
                Object::Reference(kid_b),
            ],
        });
        let names_dict = doc.add_object(dictionary! { "Dests" => dests_tree });
        let dests_dict = doc.add_object(dictionary! {
            "Intro" => vec![Object::Reference(p1), Object::Name(b"Fit".to_vec())],
        });
        let catalog = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Dests" => dests_dict,
            "Names" => names_dict,
        });
        doc.trailer.set("Root", catalog);

        let mut page_map = BTreeMap::new();
        page_map.insert(p1, 1);
        page_map.insert(p2, 2);
        page_map.insert(p3, 3);

        assert_eq!(
            resolve_dest_page(&doc, &Object::Name(b"Intro".to_vec()), &page_map),
            Some(1)
        );
        assert_eq!(
            resolve_dest_page(
                &doc,
                &Object::String(b"ch2".to_vec(), lopdf::StringFormat::Literal),
                &page_map,
            ),
            Some(2)
        );
        assert_eq!(
            resolve_dest_page(
                &doc,
                &Object::String(b"sec3".to_vec(), lopdf::StringFormat::Literal),
                &page_map,
            ),
            Some(3)
        );
        assert_eq!(
            resolve_dest_page(
                &doc,
                &Object::String(b"missing".to_vec(), lopdf::StringFormat::Literal),
                &page_map,
            ),
            None
        );
    }
}
