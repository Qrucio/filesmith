//! Virtualized reader for large text and code files (> 1 MiB, up to 256 MiB).
use super::*;
use crate::syntax::{self, Lang};
use rune::Span;

const LINE_H: f32 = 22.;
// A small block amortizes Rune's per-row keys for files with millions of lines.
const BLOCK: usize = 8;
const MAX_MATCHES: usize = 5_000;
const MAX_CLIPBOARD_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct LargeDoc {
    pub text: Arc<String>,
    /// Start byte offset of every line.
    pub lines: Arc<[usize]>,
    pub lang: Option<Lang>,
    pub bytes: u64,
    pub scroll_y: f32,
    target_line: Option<usize>,
    pending: Option<Arc<()>>,
    failure: Option<&'static str>,
    /// `(line_index, col_byte_start, col_byte_end)`
    pub matches: Vec<(usize, usize, usize)>,
    pub active_match: usize,
    pub truncated_matches: bool,
}

impl LargeDoc {
    pub(crate) fn from_string(text: String, lang: Option<Lang>) -> Self {
        let bytes = text.len() as u64;
        let mut lines = Vec::with_capacity((text.len() / 48).max(16));
        lines.push(0);
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                lines.push(i + 1);
            }
        }
        Self {
            text: Arc::new(text),
            lines: Arc::from(lines),
            lang,
            bytes,
            scroll_y: 0.,
            target_line: None,
            pending: None,
            failure: None,
            matches: Vec::new(),
            active_match: 0,
            truncated_matches: false,
        }
    }

    pub(crate) fn line_text(&self, idx: usize) -> &str {
        let Some(&start) = self.lines.get(idx) else {
            return "";
        };
        let end = self
            .lines
            .get(idx + 1)
            .map_or(self.text.len(), |&next| next.saturating_sub(1));
        let slice = self.text.get(start..end.max(start)).unwrap_or("");
        slice.strip_suffix('\r').unwrap_or(slice)
    }

    pub(super) fn first_visible_line(&self, scale: f32) -> usize {
        ((self.scroll_y / (LINE_H * scale)) as usize + 1).min(self.lines.len())
    }

    pub(super) fn goto(&mut self, id: u64, n: usize, tx: &mut Tx) {
        let line = n.clamp(1, self.lines.len()) - 1;
        self.target_line = Some(line);
        Self::scroll_line(id, line, tx);
    }

    fn scroll_line(id: u64, line: usize, tx: &mut Tx) {
        tx.scroll_center_unless_visible_in_instant(
            format!("large-scroll-{id}"),
            format!("block-{id}-{}", line / BLOCK),
        );
    }

    fn reveal(&self, id: u64, tx: &mut Tx) {
        if let Some(&(line, ..)) = self.matches.get(self.active_match) {
            Self::scroll_line(id, line, tx);
        }
    }
}

// Case-insensitive literal matching returns UTF-8 byte ranges in the original
// buffer. Limit each scan to a block of complete lines so a newer query can
// interrupt an obsolete one without ever copying or lowercasing the file.
type Hit = (usize, usize, usize);
fn search(
    text: &str,
    lines: &[usize],
    query: &str,
    cancelled: impl Fn() -> bool,
) -> Option<Result<(Vec<Hit>, bool), &'static str>> {
    if query.is_empty() {
        return Some(Ok((vec![], false)));
    }
    if query.contains(['\r', '\n']) {
        return Some(Err("Use one line"));
    }
    if query.len() > 4096 {
        return Some(Err("Query too long"));
    }
    let Ok(pattern) = regex::RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
    else {
        return Some(Err("Query too long"));
    };
    let mut hits = Vec::new();
    let mut row = 0;
    while row < lines.len() {
        if cancelled() {
            return None;
        }
        let start = lines[row];
        let next = lines.partition_point(|&offset| offset < start + 512 * 1024);
        let end = lines.get(next).copied().unwrap_or(text.len());
        for m in pattern.find_iter(&text[start..end]) {
            if hits.len() == MAX_MATCHES {
                return Some(Ok((hits, true)));
            }
            let at = start + m.start();
            row += lines[row..next].partition_point(|&p| p <= at) - 1;
            hits.push((row, at - lines[row], start + m.end() - lines[row]));
        }
        row = next;
    }
    Some(Ok((hits, false)))
}

fn search_changed(s: &mut State, tx: &mut Tx) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some(d) = s.doc_mut() else { return };
    let Some(doc) = d.large_doc.as_mut() else {
        return;
    };
    let id = d.id;
    let query = d.find_input.text.trim().to_owned();
    doc.pending = None;
    doc.matches.clear();
    doc.active_match = 0;
    doc.truncated_matches = false;
    doc.failure = None;
    tx.instant();
    if query.is_empty() {
        return;
    }
    // The document holds the sole strong reference. Closing the tab, clearing
    // Find or typing another character cancels queued and in-flight work.
    let ticket = Arc::new(());
    let current = Arc::downgrade(&ticket);
    doc.pending = Some(ticket);
    let text = doc.text.clone();
    let lines = doc.lines.clone();
    let job = rune::task::spawn_after(
        "Find in file",
        std::time::Duration::from_millis(65),
        move || {
            if current.strong_count() == 0 {
                return;
            }
            let Some(result) = search(&text, &lines, &query, || current.strong_count() == 0) else {
                return;
            };
            handle.update(move |s: &mut State, tx: &mut Tx| {
                let active = s.doc().is_some_and(|d| d.id == id && d.find_open);
                let Some(doc) = s
                    .docs
                    .iter_mut()
                    .find(|d| d.id == id)
                    .and_then(|d| d.large_doc.as_mut())
                else {
                    return;
                };
                if current.strong_count() == 0 {
                    return;
                }
                doc.pending = None;
                match result {
                    Ok((hits, truncated)) => {
                        doc.matches = hits;
                        doc.truncated_matches = truncated;
                        if active {
                            doc.reveal(id, tx);
                        }
                    }
                    Err(reason) => doc.failure = Some(reason),
                }
                tx.instant();
            });
        },
    );
    if job.is_err() {
        doc.pending = None;
        doc.failure = Some("Search unavailable");
    }
}

pub(super) fn jump_match(s: &mut State, delta: isize, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    let Some(doc) = d.large_doc.as_mut() else {
        return;
    };
    if doc.matches.is_empty() {
        return;
    }
    doc.active_match =
        (doc.active_match as isize + delta).rem_euclid(doc.matches.len() as isize) as usize;
    doc.reveal(d.id, tx);
    tx.instant();
}

// Bound shaping/tokenization even for a minified file with a single huge line.
// Show an excerpt around the active hit when it would otherwise be clipped.
fn excerpt(
    line: &str,
    active: Option<Hit>,
    cols: usize,
) -> (String, std::ops::Range<usize>, usize) {
    let mut start = 0;
    if let Some((_, at, end)) = active
        && end > cols
        && line[..end].chars().take(cols + 1).count() > cols
    {
        start = line[..at]
            .char_indices()
            .rev()
            .nth(cols / 4)
            .map_or(0, |(i, _)| i);
    }
    let part = &line[start..];
    let mut out = if start > 0 {
        "…".to_string()
    } else {
        String::new()
    };
    let prefix = out.len();
    let end = part
        .char_indices()
        .nth(cols)
        .map_or(line.len(), |(index, _)| start + index);
    out.push_str(&line[start..end]);
    if end < line.len() {
        out.push('…');
    }
    (out, start..end, prefix)
}

fn line_spans(line: &str, lang: Option<Lang>, t: &Theme) -> Vec<Span> {
    let mut spans = Vec::new();
    if let Some(lang) = lang {
        for tok in syntax::highlight(line, lang) {
            if tok.start < tok.end && tok.end <= line.len() {
                spans.push(Span::new(tok.start, tok.end).color(syntax::token_color(tok.kind, t)));
            }
        }
    }
    spans
}

fn toolbar(s: &State, d: &Doc, doc: &LargeDoc, t: &Theme, width: f32) -> El {
    let ic = &s.icons;
    let id = d.id;
    let lang_label = doc.lang.map_or("Plain text", Lang::label);
    let count = doc.lines.len();
    let label = if count == 1 {
        "1 line".into()
    } else {
        format!("{count} lines")
    };
    let detail = if width < 620. {
        format!("{label} · Read-only")
    } else {
        format!("{} · {label} · Read-only", engine::format_bytes(doc.bytes))
    };
    let mut bar = row()
        .key("text-toolbar")
        .w(width)
        .h(44.)
        .px(12.)
        .gap(6.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line);

    let window_w = s.window_w.get();
    if d.explorer.is_some() && !d.explorer_visible(window_w) {
        bar = bar.child(
            t.icon_btn(
                "toggle-explorer",
                "Show files (Ctrl+Shift+E)",
                &ic.sidebar,
                false,
            )
            .size(28., 28.)
            .radius(6.)
            .no_focus_ring()
            .on_press(move |s: &mut State, tx: &mut Tx| explorer::toggle(s, window_w, tx)),
        );
    }

    bar = bar
        .child(t.label(lang_label, 13., 500., t.muted).pl(2.))
        .child(t.vdivider(14.))
        .child(t.number(detail, t.soft))
        .child(el().grow(1.))
        .child(
            t.icon_btn("txt-find", "Find (Ctrl+F)", &ic.search, d.find_open)
                .size(28., 28.)
                .radius(6.)
                .no_focus_ring()
                .on_press(open_find),
        )
        .child(
            t.ghost_icon_label("large-copy", "Copy all", &ic.file_text, false)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(d) = s.docs.iter().find(|d| d.id == id)
                        && let Some(ld) = d.large_doc.as_ref()
                    {
                        if ld.bytes > MAX_CLIPBOARD_BYTES {
                            s.message = format!(
                                "File is too large to copy all at once ({}). Select text instead.",
                                engine::format_bytes(ld.bytes)
                            );
                        } else {
                            tx.copy((*ld.text).clone());
                            feedback::copied(s, "Text copied", tx);
                        }
                    }
                }),
        );
    if s.docs.len() == 1 {
        bar = bar.child(open_button(s, t));
    }
    bar
}

fn find_bar(d: &Doc, doc: &LargeDoc, t: &Theme, ic: &Icons, width: f32) -> El {
    let status = if let Some(reason) = doc.failure {
        reason.into()
    } else if doc.pending.is_some() {
        "Searching…".into()
    } else if d.find_input.text.trim().is_empty() {
        String::new()
    } else if doc.matches.is_empty() {
        "No matches".into()
    } else {
        let plus = if doc.truncated_matches { "+" } else { "" };
        format!("{} / {}{plus}", doc.active_match + 1, doc.matches.len())
    };
    text_view::find_bar(
        d,
        t,
        ic,
        width,
        status,
        !doc.matches.is_empty(),
        search_changed,
        jump_match,
    )
}

struct LineStyle<'a> {
    doc: &'a LargeDoc,
    theme: &'a Theme,
    mono: &'a rune::TextStyle,
    columns: usize,
    gutter_w: f32,
    scale: f32,
    target: Option<usize>,
}

impl LineStyle<'_> {
    fn render(&self, id: u64, i: usize, hits: &[Hit], active: Option<Hit>) -> El {
        let theme = self.theme;
        let is_active_line = active.is_some() || self.target == Some(i);
        let (text, range, prefix) = excerpt(self.doc.line_text(i), active, self.columns);
        let mut spans = line_spans(&text, self.doc.lang, theme);
        if !hits.is_empty() {
            let first = hits.partition_point(|&(line, ..)| line < i);
            for &hit @ (row, a, b) in &hits[first..] {
                if row != i || a >= range.end {
                    break;
                }
                if b <= range.start {
                    continue;
                }
                let fill = if Some(hit) == active {
                    "#6b93ff88"
                } else {
                    "#6b93ff38"
                };
                spans.push(
                    Span::new(
                        a.saturating_sub(range.start) + prefix,
                        b.min(range.end) - range.start + prefix,
                    )
                    .bg(color(fill), 2.),
                );
            }
        }
        let content = if spans.is_empty() {
            rune::text(text).font(self.mono.clone()).color(theme.ink)
        } else {
            rune::rich(text, spans)
                .font(self.mono.clone())
                .color(theme.ink)
        };
        row()
            .key(format!("ll-{id}-{i}"))
            .w_full()
            .h(LINE_H * self.scale)
            .center_y()
            .fill(if is_active_line {
                color(if theme.light {
                    "#2452ff14"
                } else {
                    "#6b93ff1c"
                })
            } else {
                Color::TRANSPARENT
            })
            .child(
                row()
                    .w(self.gutter_w)
                    .h(LINE_H * self.scale)
                    .pr(12.)
                    .center_y()
                    .border_sides([0., 1., 0., 0.], theme.line)
                    .child(el().grow(1.))
                    .child(theme.mono((i + 1).to_string(), 12. * self.scale, 400., theme.soft)),
            )
            .child(content.pl(10.).grow(1.))
    }
}

pub(crate) fn view(s: &State, d: &Doc, doc: &LargeDoc, t: &Theme, width: f32, height: f32) -> El {
    let id = d.id;
    let root = col()
        .key("large-text-reader")
        .size(width, height)
        .fill(t.paper_bg())
        .child(if d.find_open {
            find_bar(d, doc, t, &s.icons, width)
        } else if let Some(input) = &d.goto_input {
            text_view::goto_bar(input, t, &s.icons, width, doc.lines.len())
        } else {
            toolbar(s, d, doc, t, width)
        });
    let scale = s.font_scale;
    let target = if d.find_open { None } else { doc.target_line };
    let line_count = doc.lines.len();
    let digits = line_count.to_string().len().max(3);
    let gutter_w = (digits as f32 * 8.5 * scale + 22.).round();
    let row_h = (height - 44.).max(120.);
    let columns = ((width - gutter_w - 26.) / (8.1 * scale)).max(16.) as usize;
    let mono = rune::TextStyle::new(13.5 * scale, 400.)
        .family(rune::Family::Named("IBM Plex Mono"))
        .lh(LINE_H * scale);
    let light = t.light;
    let searching = d.find_open && !doc.matches.is_empty();

    let rows = col()
        .key(format!("large-lines-{id}"))
        .w_full()
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            line_count.div_ceil(BLOCK),
            LINE_H * scale * BLOCK as f32,
            move |_: &State, block| format!("block-{id}-{block}").into(),
            move |s: &State, block| {
                let Some(ld) = s.doc().and_then(|d| d.large_doc.as_ref()) else {
                    return el();
                };
                let start = block * BLOCK;
                let end = (start + BLOCK).min(line_count);
                let hits = if searching {
                    let from = ld.matches.partition_point(|&(line, ..)| line < start);
                    let to = ld.matches.partition_point(|&(line, ..)| line < end);
                    &ld.matches[from..to]
                } else {
                    &[]
                };
                let selected = ld
                    .matches
                    .get(ld.active_match)
                    .copied()
                    .filter(|&(line, ..)| searching && (start..end).contains(&line));
                rune::memo(
                    format!("text-block-{id}-{block}"),
                    (columns, light, hits, selected, target, scale.to_bits()),
                    || {
                        let theme = Theme::new(light, width);
                        let style = LineStyle {
                            doc: ld,
                            theme: &theme,
                            mono: &mono,
                            columns,
                            gutter_w,
                            scale,
                            target,
                        };
                        let mut group = col().w_full().h((end - start) as f32 * LINE_H * scale);
                        for i in start..end {
                            let active = selected.filter(|&(line, ..)| line == i);
                            group = group.child(style.render(id, i, hits, active));
                        }
                        group
                    },
                )
            },
        )
        // Read-only documents keep stable line keys for the whole tab lifetime.
        .virtual_rows_version(id)
        .virtual_overscan(0.1, 0.1);

    let scroll_y = doc.scroll_y;
    root.child(
        col()
            .key(format!("large-scroll-{id}"))
            .size(width, row_h)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .on_mount(move |_: &mut State, tx| {
                if scroll_y > 0. {
                    tx.scroll_to_instant(format!("large-scroll-{id}"), 0., scroll_y);
                }
                tx.live_only();
            })
            .on_scroll_offset_state(move |s: &mut State, pos: rune::ScrollPos, tx| {
                if let Some(doc) = s
                    .doc_mut()
                    .filter(|d| d.id == id)
                    .and_then(|d| d.large_doc.as_mut())
                {
                    doc.scroll_y = pos.offset[1].max(0.);
                }
                tx.live_only();
            })
            .child(rows),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goto_uses_scaled_line_height_and_clamps_to_last_block() {
        let mut doc = LargeDoc::from_string("row\n".repeat(34), None);
        let mut tx = Tx::default();
        doc.scroll_y = LINE_H * 1.5 * 9.;
        assert_eq!(doc.first_visible_line(1.5), 10);
        doc.goto(7, 10, &mut tx);
        assert_eq!(doc.target_line, Some(9));
        doc.goto(7, 500, &mut tx);
        assert_eq!(doc.target_line, Some(34));
    }

    #[test]
    fn indexes_and_searches_large_buffer_cleanly() {
        let mut buf = String::new();
        for i in 0..5000 {
            buf.push_str(&format!(
                "line {i}: hello world {}\n",
                if i == 4200 { "NEEDLE" } else { "filler" }
            ));
        }
        let doc = LargeDoc::from_string(buf, None);
        assert_eq!(doc.lines.len(), 5001);
        assert!(doc.line_text(4200).contains("NEEDLE"));
        let (hits, more) = search(&doc.text, &doc.lines, "needle", || false)
            .unwrap()
            .unwrap();
        assert_eq!(hits, [(4200, 23, 29)]);
        assert!(!more);
    }
    #[test]
    fn utf8_literal_results_keep_offsets_across_blocks() {
        let doc = LargeDoc::from_string(format!("{}\r\nÉ.π é.Π\r\néxπ", "x".repeat(600000)), None);
        let (hits, _) = search(&doc.text, &doc.lines, "é.π", || false)
            .unwrap()
            .unwrap();
        assert_eq!(hits, [(1, 0, 5), (1, 6, 11)]);
        assert!(search(&doc.text, &doc.lines, "é", || true).is_none());
        let (hits, more) = search(&doc.text, &doc.lines, "X", || false)
            .unwrap()
            .unwrap();
        assert_eq!(hits.len(), MAX_MATCHES);
        assert!(more);
    }
    #[test]
    fn excerpt_keeps_distant_hit_and_utf8_boundaries() {
        let line = format!("{}NEEDLE{}", "α".repeat(8000), "🌅".repeat(1000));
        let (text, range, prefix) = excerpt(&line, Some((0, 16000, 16006)), 80);
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert_eq!(
            &text[16000 - range.start + prefix..16006 - range.start + prefix],
            "NEEDLE"
        );
        assert!(text.chars().count() <= 82);
    }
}
