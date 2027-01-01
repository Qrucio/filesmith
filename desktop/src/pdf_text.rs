use crate::engine::{command, run};
use quick_xml::Reader;
use quick_xml::events::Event;
use std::path::Path;

/// Normalized rectangle `[0..=1]` in upright, visible (CropBox + Rotate) page coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PdfRect {
    pub fn clamped(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        let a = x1.min(x2).clamp(0.0, 1.0);
        let b = y1.min(y2).clamp(0.0, 1.0);
        let c = x1.max(x2).clamp(0.0, 1.0);
        let d = y1.max(y2).clamp(0.0, 1.0);
        Self {
            x: a,
            y: b,
            w: (c - a).max(0.0),
            h: (d - b).max(0.0),
        }
    }
}

/// Extracted selectable line of text on a PDF page (from `pdftotext -bbox-layout`).
#[derive(Clone, Debug)]
pub struct PdfTextRun {
    pub rect: PdfRect,
    pub text: String,
    /// Estimated font size in PDF points (at scale 1.0).
    pub size: f32,
    pub page_w: f32,
    // Byte start and horizontal span in the containing line. Poppler already
    // supplies these during background extraction, no second pass needed.
    words: Box<[(u32, f32, f32)]>,
}

impl PdfTextRun {
    /// Convert a link rectangle to the corresponding selectable glyph range.
    pub fn link_range(&self, rect: PdfRect) -> Option<std::ops::Range<usize>> {
        let y = self.rect.y + self.rect.h / 2.;
        if y < rect.y || y > rect.y + rect.h {
            return None;
        }
        let mut words = self
            .words
            .iter()
            .enumerate()
            .filter(|(_, (_, left, right))| {
                let mid = (left + right) / 2.;
                mid >= rect.x && mid <= rect.x + rect.w
            });
        let (first, &(start, ..)) = words.next()?;
        let last = words.next_back().map_or(first, |(i, _)| i);
        let end = self
            .words
            .get(last + 1)
            .map_or(self.text.len(), |w| (w.0 as usize).saturating_sub(1));
        Some(start as usize..end)
    }

    pub fn match_rect(&self, start: usize, end: usize) -> PdfRect {
        let first = self
            .words
            .partition_point(|w| w.0 as usize <= start)
            .saturating_sub(1);
        let last = self
            .words
            .partition_point(|w| (w.0 as usize) < end)
            .max(first + 1);
        let Some(matched) = self.words.get(first..last) else {
            return self.rect;
        };
        let mut left = 1.0_f32;
        let mut right = 0.0_f32;
        for &(_, x0, x1) in matched {
            if x1 <= x0 {
                return self.rect;
            }
            left = left.min(x0);
            right = right.max(x1);
        }
        PdfRect {
            x: left,
            w: right - left,
            ..self.rect
        }
    }

    /// Compute a tight normalized bounding rect for an arbitrary byte selection
    /// `[start..end)` in `self.text`, interpolating linearly within partial words.
    pub fn selection_rect(&self, start: usize, end: usize) -> Option<PdfRect> {
        let len = self.text.len();
        if len == 0 {
            return None;
        }
        let s = start.min(len);
        let e = end.min(len);
        if s >= e {
            return None;
        }
        if self.words.is_empty() {
            let f0 = s as f32 / len as f32;
            let f1 = e as f32 / len as f32;
            return Some(PdfRect {
                x: (self.rect.x + self.rect.w * f0).clamp(0.0, 1.0),
                w: (self.rect.w * (f1 - f0)).max(0.001),
                ..self.rect
            });
        }
        let word_end_byte = |idx: usize| -> usize {
            self.words
                .get(idx + 1)
                .map(|w| (w.0 as usize).saturating_sub(1))
                .unwrap_or(len)
                .max(self.words[idx].0 as usize)
        };
        let interp_word_x = |idx: usize, byte_pos: usize, clamp_end: bool| -> f32 {
            let (ws_u32, x0, x1) = self.words[idx];
            let ws = ws_u32 as usize;
            let we = word_end_byte(idx);
            if byte_pos <= ws {
                return x0;
            }
            if byte_pos >= we {
                return x1;
            }
            if we <= ws {
                return if clamp_end { x1 } else { x0 };
            }
            let frac = (byte_pos - ws) as f32 / (we - ws) as f32;
            x0 + (x1 - x0) * frac
        };
        // Skip leading/trailing whitespace between words.
        let trim_start = self
            .text
            .get(s..e)
            .and_then(|sl| sl.find(|c: char| !c.is_whitespace()).map(|o| s + o))
            .unwrap_or(s);
        let trim_end = self
            .text
            .get(trim_start..e)
            .and_then(|sl| {
                sl.rfind(|c: char| !c.is_whitespace())
                    .map(|o| trim_start + o + sl[o..].chars().next().map_or(1, char::len_utf8))
            })
            .unwrap_or(e);
        if trim_start >= trim_end {
            return None;
        }
        let first = self
            .words
            .partition_point(|w| w.0 as usize <= trim_start)
            .saturating_sub(1);
        let last = self
            .words
            .partition_point(|w| (w.0 as usize) < trim_end)
            .saturating_sub(1)
            .max(first);
        let x0 = interp_word_x(first, trim_start, false);
        let x1 = interp_word_x(last, trim_end, true);
        let left = x0.min(x1).clamp(0.0, 1.0);
        let right = x0.max(x1).clamp(0.0, 1.0);
        if right <= left {
            return Some(self.rect);
        }
        Some(PdfRect {
            x: left,
            w: (right - left).max(0.001),
            ..self.rect
        })
    }

    /// Snap a horizontal sweep `[x0, x1]` (normalized `[0..=1]`) onto the tight union of
    /// words overlapped by the sweep (with `pad_x` tolerance). Falls back to clamping the
    /// line rect when word boxes are unavailable.
    pub fn snap_span_rect(&self, x0: f32, x1: f32, pad_x: f32) -> Option<PdfRect> {
        let lo = x0.min(x1) - pad_x;
        let hi = x0.max(x1) + pad_x;
        if hi < self.rect.x || lo > self.rect.x + self.rect.w {
            return None;
        }
        if self.words.is_empty() {
            let left = lo.max(self.rect.x).clamp(0.0, 1.0);
            let right = hi.min(self.rect.x + self.rect.w).clamp(0.0, 1.0);
            return (right > left).then_some(PdfRect {
                x: left,
                w: (right - left).max(0.001),
                ..self.rect
            });
        }
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for &(_, wx0, wx1) in self.words.iter() {
            if wx1 >= lo && wx0 <= hi {
                min_x = min_x.min(wx0);
                max_x = max_x.max(wx1);
            }
        }
        if !min_x.is_finite() || max_x <= min_x {
            return None;
        }
        Some(PdfRect {
            x: min_x.clamp(0.0, 1.0),
            w: (max_x - min_x).clamp(0.001, 1.0),
            ..self.rect
        })
    }

    /// Build a `PdfTextRun` from explicit word `(x0, x1)` spans (primarily for unit tests).
    #[cfg(test)]
    pub fn from_words_for_test(rect: PdfRect, words: &[(f32, f32)], page_w: f32) -> Self {
        let mut text = String::new();
        let mut bounds = Vec::with_capacity(words.len());
        for (i, &(x0, x1)) in words.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            bounds.push((text.len() as u32, x0, x1));
            text.push('w');
        }
        Self {
            rect,
            text,
            size: 12.0,
            page_w,
            words: bounds.into_boxed_slice(),
        }
    }
}
/// Extract per-page text lines with exact bounding boxes using Poppler's `pdftotext -bbox-layout`.
pub fn extract_text_runs(path: &Path) -> Vec<Vec<PdfTextRun>> {
    let Ok(bytes) = run(command("pdftotext").arg("-bbox-layout").arg(path).arg("-")) else {
        return Vec::new();
    };
    parse_bbox_xml(&bytes)
}

pub fn parse_bbox_xml(bytes: &[u8]) -> Vec<Vec<PdfTextRun>> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut pages: Vec<Vec<PdfTextRun>> = Vec::new();
    let mut cur_page: Option<(f32, f32, Vec<PdfTextRun>)> = None;
    let mut cur_line: Option<(f32, f32, f32, f32, String)> = None;
    let mut bounds = Vec::new();
    let mut word_x = (0., 0.);
    let mut in_word = false;
    let mut cur_word = String::new();

    let attr_f32 = |e: &quick_xml::events::BytesStart<'_>, name: &[u8]| -> Option<f32> {
        for a in e.attributes().flatten() {
            if a.key.as_ref() == name {
                return std::str::from_utf8(&a.value).ok()?.parse::<f32>().ok();
            }
        }
        None
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"page" => {
                    let w = attr_f32(e, b"width").unwrap_or(612.0).max(1.0);
                    let h = attr_f32(e, b"height").unwrap_or(792.0).max(1.0);
                    cur_page = Some((w, h, Vec::new()));
                }
                b"line" => {
                    let x0 = attr_f32(e, b"xMin").unwrap_or(0.0);
                    let y0 = attr_f32(e, b"yMin").unwrap_or(0.0);
                    let x1 = attr_f32(e, b"xMax").unwrap_or(x0);
                    let y1 = attr_f32(e, b"yMax").unwrap_or(y0);
                    cur_line = Some((x0, y0, x1, y1, String::new()));
                    bounds.clear();
                }
                b"word" => {
                    word_x = (
                        attr_f32(e, b"xMin").unwrap_or(0.),
                        attr_f32(e, b"xMax").unwrap_or(0.),
                    );
                    in_word = true;
                    cur_word.clear();
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_word => {
                if let Ok(t) = e.xml_content() {
                    cur_word.push_str(&t);
                }
            }
            Ok(Event::GeneralRef(ref e)) if in_word => {
                if let Ok(Some(ch)) = e.resolve_char_ref() {
                    cur_word.push(ch);
                } else if let Ok(name) = e.decode() {
                    match name.as_ref() {
                        "amp" => cur_word.push('&'),
                        "lt" => cur_word.push('<'),
                        "gt" => cur_word.push('>'),
                        "quot" => cur_word.push('"'),
                        "apos" => cur_word.push('\''),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                b"word" => {
                    in_word = false;
                    let w = cur_word.trim();
                    if !w.is_empty()
                        && let Some((_, _, _, _, text)) = cur_line.as_mut()
                        && let Some((pw, _, _)) = cur_page.as_ref()
                    {
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        bounds.push((
                            text.len() as u32,
                            (word_x.0 / pw).clamp(0., 1.),
                            (word_x.1 / pw).clamp(0., 1.),
                        ));
                        text.push_str(w);
                    }
                    cur_word.clear();
                }
                b"line" => {
                    if let (Some((x0, y0, x1, y1, text)), Some((pw, ph, runs))) =
                        (cur_line.take(), cur_page.as_mut())
                    {
                        if !text.is_empty() && x1 > x0 && y1 > y0 {
                            let h_pt = (y1 - y0).max(4.0);
                            let size = (h_pt * 0.90).clamp(5.0, 144.0);
                            runs.push(PdfTextRun {
                                rect: PdfRect::clamped(
                                    x0 / *pw,
                                    (y0 - h_pt * 0.08) / *ph,
                                    (x1 + 2.0) / *pw,
                                    (y1 + h_pt * 0.14) / *ph,
                                ),
                                text,
                                size: (size * 2.0).round() / 2.0,
                                page_w: *pw,
                                words: std::mem::take(&mut bounds).into_boxed_slice(),
                            });
                        }
                    }
                }
                b"page" => {
                    if let Some((_, _, runs)) = cur_page.take() {
                        pages.push(runs);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    pages
}

pub fn rotate_rect_cw(r: PdfRect, ui_rot: u8) -> PdfRect {
    match ui_rot % 4 {
        1 => PdfRect::clamped(1.0 - (r.y + r.h), r.x, 1.0 - r.y, r.x + r.w),
        2 => PdfRect::clamped(1.0 - (r.x + r.w), 1.0 - (r.y + r.h), 1.0 - r.x, 1.0 - r.y),
        3 => PdfRect::clamped(r.y, 1.0 - (r.x + r.w), r.y + r.h, 1.0 - r.x),
        _ => r,
    }
}
