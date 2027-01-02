//! Search open tabs and the in-memory closed list without loading their files.
use super::*;
use std::path::Path;

const PAGE_STEP: usize = 6;
const FIND_LABEL: &str = if cfg!(target_os = "macos") {
    "Find file (⌘K)"
} else {
    "Find file (Ctrl+K)"
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Destination {
    Open(u64),
    Closed(usize),
}

pub(crate) struct Switcher {
    query: TextEdit,
    cursor: usize,
}

fn dialog_layout(w: f32, h: f32) -> (f32, f32, f32, f32) {
    let side = if w < 520. { 24. } else { 64. };
    let width = (w - side).clamp(0., 526.);
    let top = if h < 420. {
        (h * 0.08).round().max(12.)
    } else {
        (h * 0.17).round()
    };
    let max_h = (h - top - 104.).clamp(44., 384.);
    let parent_max_w = (width * 0.30).clamp(80., 148.);
    (width, top, max_h, parent_max_w)
}

fn folder(path: &Path, full: bool) -> String {
    let parent = path.parent().unwrap_or(Path::new(""));
    if !full && let Some(name) = parent.file_name() {
        return name.to_string_lossy().into_owned();
    }
    parent.to_string_lossy().into_owned()
}

pub(crate) fn recent(s: &State, t: &Theme, width: f32) -> El {
    let files = results(s);
    let mut list = col().w(width).gap(2.).child(
        row()
            .w_full()
            .pl(10.)
            .center_y()
            .child(t.label("Recently closed", 14., 500., t.muted))
            .child(el().grow(1.))
            .child(
                t.icon_btn("recent-search", FIND_LABEL, &s.icons.search, false)
                    .on_press(show),
            ),
    );
    for &(dest, path) in files.iter().take(4) {
        let Destination::Closed(i) = dest else {
            continue;
        };
        let same_name = files
            .iter()
            .filter(|(_, p)| p.file_name() == path.file_name())
            .count()
            > 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let icon = file_icon(&s.icons, Kind::of(path).unwrap_or(Kind::Text));
        list = list.child(
            row()
                .key(format!("recent-{i}"))
                .role("button")
                .focusable(true)
                .label(format!("Reopen {name}"))
                .help(path.to_string_lossy().as_ref())
                .help_delay(0.5)
                .w_full()
                .h(50.)
                .px(10.)
                .gap(12.)
                .center_y()
                .cursor(Cursor::Pointer)
                .radius(7.)
                .hover(t.hover)
                .press(t.active_bg)
                .child(t.icon(icon, 18., t.muted))
                .child(
                    col()
                        .w((width - 50.).max(0.))
                        .gap(1.)
                        .child(t.label(name, 14., 500., t.ink).w_full().truncate_middle())
                        .child(
                            t.label(folder(path, same_name), 12., 400., t.soft)
                                .w_full()
                                .truncate_middle(),
                        ),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| choose(s, dest, tx)),
        );
    }
    list
}

fn fuzzy_score(text: &str, needle: &str) -> Option<i32> {
    let mut chars = needle.chars();
    let mut target = chars.next()?;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;
    let mut prev_char: Option<char> = None;
    for (idx, ch) in text.chars().enumerate() {
        if ch == target {
            score += 1;
            if prev_match == Some(idx.saturating_sub(1)) {
                score += 6;
            }
            if idx == 0 || prev_char.is_some_and(|p| matches!(p, '/' | '\\' | '-' | '_' | '.' | ' '))
            {
                score += 4;
            }
            prev_match = Some(idx);
            match chars.next() {
                Some(next) => target = next,
                None => return Some(score),
            }
        }
        prev_char = Some(ch);
    }
    None
}

fn match_score(path: &Path, words: &[&str]) -> Option<i32> {
    if words.is_empty() {
        return Some(0);
    }
    let full = path.to_string_lossy().to_lowercase();
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let mut total = 0i32;
    for word in words {
        if name.contains(word) {
            total += 1000;
        } else if full.contains(word) {
            total += 500;
        } else if let Some(s) = fuzzy_score(&name, word) {
            total += 100 + s;
        } else if let Some(s) = fuzzy_score(&full, word) {
            total += s;
        } else {
            return None;
        }
    }
    Some(total)
}

fn results(s: &State) -> Vec<(Destination, &Path)> {
    let query = s
        .switcher
        .as_ref()
        .map(|v| v.query.text.to_lowercase())
        .unwrap_or_default();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut open = HashSet::new();
    let mut scored = Vec::new();
    let mut order = 0usize;
    for doc in &s.docs {
        if let Some(path) = doc.path.as_deref() {
            open.insert(path);
            if let Some(score) = match_score(path, &words) {
                scored.push((score, order, Destination::Open(doc.id), path));
                order += 1;
            }
        }
    }
    for (i, entry) in s.closed.iter().enumerate() {
        let tab = &entry.tab;
        if open.insert(&tab.path)
            && let Some(score) = match_score(&tab.path, &words)
        {
            scored.push((score, order, Destination::Closed(i), tab.path.as_path()));
            order += 1;
        }
    }
    if !words.is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    scored.into_iter().map(|(_, _, dest, path)| (dest, path)).collect()
}

pub(crate) fn show(s: &mut State, tx: &mut Tx) {
    s.switcher = Some(Switcher {
        query: TextEdit::new(""),
        cursor: 0,
    });
    let items = results(s);
    let has_items = !items.is_empty();
    let active = s.doc().map(|d| Destination::Open(d.id));
    let cursor = items.iter().position(|&(dest, _)| Some(dest) == active).unwrap_or(0);
    if let Some(v) = &mut s.switcher {
        v.cursor = cursor;
    }
    tx.focus("tab-query", false);
    if has_items {
        tx.scroll_into_view(format!("result-{cursor}"));
    }
    tx.animated();
}

pub(crate) fn dismiss(s: &mut State, tx: &mut Tx) {
    s.switcher = None;
    s.focus_document(tx);
    tx.animated();
}

fn choose(s: &mut State, dest: Destination, tx: &mut Tx) {
    s.switcher = None;
    match dest {
        Destination::Open(id) => {
            if let Some(i) = s.docs.iter().position(|d| d.id == id) {
                s.select_tab(i);
            }
        }
        Destination::Closed(i) => s.reopen_at(i),
    }
    s.reveal(tx);
}

fn move_cursor(cursor: usize, count: usize, key: &Key) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let cur = cursor.min(count - 1);
    Some(match key {
        Key::Up => (cur + count - 1) % count,
        Key::Down => (cur + 1) % count,
        Key::PageUp => cur.saturating_sub(PAGE_STEP),
        Key::PageDown => (cur + PAGE_STEP).min(count - 1),
        _ => return None,
    })
}

fn navigate(s: &mut State, key: &Key, tx: &mut Tx) -> bool {
    match key {
        Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
            let count = results(s).len();
            if let Some(v) = &mut s.switcher
                && let Some(next) = move_cursor(v.cursor, count, key)
            {
                v.cursor = next;
                tx.scroll_into_view(format!("result-{next}"));
            }
        }
        Key::Escape | Key::Command('k') => {
            dismiss(s, tx);
        }
        _ => return false,
    }
    true
}

fn merged_match_ranges(value: &str, words: &[&str]) -> Vec<(usize, usize)> {
    if words.is_empty() {
        return Vec::new();
    }
    let (folded, offsets) = pdf::fold_with_orig_offsets(value);
    let mut ranges = Vec::new();
    for word in words {
        if word.is_empty() {
            continue;
        }
        for (start, matched) in folded.match_indices(word) {
            if matched.is_empty() {
                continue;
            }
            let last = offsets[start + matched.len() - 1];
            if let Some(ch) = value[last..].chars().next() {
                ranges.push((offsets[start], last + ch.len_utf8()));
            }
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(prev) = merged.last_mut()
            && start <= prev.1
        {
            prev.1 = prev.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

fn match_label(value: &str, words: &[&str], size: f32, weight: f32, ink: Color, t: &Theme) -> El {
    let ranges = merged_match_ranges(value, words);
    if ranges.is_empty() {
        return t.label(value, size, weight, ink);
    }
    let spans = ranges
        .into_iter()
        .map(|(start, end)| rune::Span::new(start, end).color(t.accent))
        .collect();
    rune::rich(value.to_owned(), spans)
        .font(ui::sans(size, weight))
        .color(ink)
}

pub(crate) fn dialog(s: &State, t: &Theme, w: f32, h: f32) -> El {
    let v = s.switcher.as_ref().unwrap();
    let (width, top, max_h, parent_max_w) = dialog_layout(w, h);
    let show_parent = width >= 260.;
    let press_bg = color(if t.light { "#1013201f" } else { "#ffffff24" });
    let field = text_input(&v.query, ui::sans(16., 400.).lh(22.))
        .key("tab-query")
        .label("Search files")
        .single_line()
        .grow(1.)
        .h(36.)
        .py(7.)
        .placeholder("Search by filename or folder", t.soft)
        .color(t.ink)
        .on_edit_opt(|s: &mut State| s.switcher.as_mut().map(|v| &mut v.query))
        .on_input_change(|s: &mut State, tx| {
            if let Some(v) = &mut s.switcher {
                v.cursor = 0;
            }
            tx.scroll_into_view("result-0");
        })
        .on_input_key(|s: &mut State, event, tx| navigate(s, &event.key, tx))
        .on_submit(|s: &mut State, tx| {
            if let Some(v) = &s.switcher {
                let items = results(s);
                if !items.is_empty()
                    && let Some(&(dest, _)) = items.get(v.cursor.min(items.len() - 1))
                {
                    choose(s, dest, tx);
                }
            }
        });
    let items = results(s);
    let cursor = if items.is_empty() {
        0
    } else {
        v.cursor.min(items.len() - 1)
    };
    let mut body = col()
        .key("tab-results")
        .w_full()
        .max_h(max_h)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.)
        .scroll_margin(6.);
    if items.is_empty() {
        let empty_msg = if s.docs.is_empty() && s.closed.is_empty() {
            "No open or recent files"
        } else {
            "No matching files"
        };
        body = body.child(row().w_full().h(76.).center().child(t.label(
            empty_msg,
            14.,
            400.,
            t.soft,
        )));
    }
    let mut names = HashSet::new();
    let mut duplicates = HashSet::new();
    for (_, p) in &items {
        if !names.insert(p.file_name()) {
            duplicates.insert(p.file_name());
        }
    }
    // A folder repeated down the entire list takes room from the filenames.
    // Bring it back when searching so a match on the path is visible.
    let query = v.query.text.trim().to_lowercase();
    let one_folder = query.is_empty()
        && items.len() > 1
        && items.iter().all(|(_, p)| p.parent() == items[0].1.parent());
    let words: Vec<_> = query.split_whitespace().collect();
    let mut closed = false;
    for (i, (dest, path)) in items.into_iter().enumerate() {
        let is_closed = matches!(dest, Destination::Closed(_));
        if !closed && is_closed && query.is_empty() {
            closed = true;
            if i > 0 {
                body = body.child(
                    col()
                        .w_full()
                        .h(11.)
                        .px(12.)
                        .center_y()
                        .child(el().w_full().h(1.).fill(t.line)),
                );
            }
            body = body.child(
                row()
                    .w_full()
                    .h(28.)
                    .px(12.)
                    .center_y()
                    .child(t.label("Recently closed", 12.5, 500., t.soft)),
            );
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let parent = if one_folder {
            String::new()
        } else {
            let short = s
                .distinguishing_folder(path)
                .map(str::to_owned)
                .unwrap_or_else(|| folder(path, duplicates.contains(&path.file_name())));
            if query.is_empty()
                || match_score(&Path::new(&short).join(name.as_ref()), &words).is_some()
            {
                short
            } else {
                folder(path, true)
            }
        };
        let current = s.doc().is_some_and(|d| Destination::Open(d.id) == dest);
        let selected = cursor == i;
        let icon = file_icon(&s.icons, Kind::of(path).unwrap_or(Kind::Text));
        let mut label = name.to_string();
        if !parent.is_empty() {
            label.push_str(", ");
            label.push_str(&parent);
        }
        if current {
            label.push_str(", current tab");
        } else if is_closed {
            label.push_str(", recently closed");
        }
        let mut item = row()
            .key(format!("result-{i}"))
            .role("button")
            .label(label)
            .help(path.to_string_lossy().as_ref())
            .help_delay(0.5)
            .w_full()
            .h(44.)
            .px(12.)
            .gap(12.)
            .center_y()
            .radius(7.)
            .cursor(Cursor::Pointer)
            .fill(if selected {
                t.active_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(if selected { t.active_bg } else { t.hover })
            .press(press_bg)
            .on_press(move |s: &mut State, tx: &mut Tx| choose(s, dest, tx))
            .child(t.icon(icon, 17., if selected { t.ink } else { t.soft }))
            .child(
                match_label(&name, &words, 14., 500., t.ink, t)
                    .grow(1.)
                    .truncate_middle(),
            );
        if show_parent && !parent.is_empty() {
            item = item.child(
                match_label(&parent, &words, 13., 400., t.soft, t)
                    .max_w(parent_max_w)
                    .truncate_middle(),
            );
        }
        // Ranked search can interleave open and closed files.
        let history = is_closed && !query.is_empty();
        item = item.child(
            t.icon(
                if history { &s.icons.history } else { &s.icons.check },
                15.,
                if selected { t.ink } else { t.muted },
            )
            .opacity(if current || history { 1. } else { 0. }),
        );
        body = body.child(item);
    }
    let panel = ui::floating(col())
        .key("file-switcher")
        .modal(true, |s: &mut State| s.switcher = None)
        .label("Switch file")
        .w(width)
        .radius(14.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(14., 36., color("#00000055"))
        .child(
            row()
                .h(54.)
                .w_full()
                .pl(19.)
                .pr(10.)
                .center_y()
                .gap(12.)
                .border_sides([0., 0., 1., 0.], t.line)
                .child(t.icon(&s.icons.search, 19., t.soft))
                .child(field)
                .child(
                    t.icon_btn("dismiss-switcher", "Close (Esc)", &s.icons.x, false)
                        .on_press(dismiss),
                ),
        )
        .child(col().w_full().padding(7.).child(body));
    col()
        .key("switch-overlay")
        .absolute(0., 0.)
        .size(w, h)
        .pt(top)
        .items_center()
        .transition(rune::Transition::opacity())
        .transition_motion(ui::ease(0.12), ui::ease(0.08))
        .fill(color(if t.light { "#10121a50" } else { "#02030898" }))
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_matches_all_words_across_name_and_folder() {
        let mut s = State::empty();
        for folder in ["Physics", "Chemistry"] {
            let path = PathBuf::from(format!("/{folder}/Chapter 02.pdf"));
            s.docs.push(State::make_doc(
                s.docs.len() as u64,
                Some(path),
                String::new(),
                Kind::Pdf,
            ));
        }
        s.switcher = Some(Switcher {
            query: TextEdit::new("  02   PhYS "),
            cursor: 0,
        });
        let items = results(&s);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, Destination::Open(0));
    }
    #[test]
    fn reopening_from_disk_hides_stale_history_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Notes.pdf");
        std::fs::write(&path, b"").unwrap();
        let mut s = State::new();
        for _ in 0..2 {
            s.open_external(std::slice::from_ref(&path));
            let items = results(&s);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].0, Destination::Open(s.doc().unwrap().id));
            s.close_tab(0);
        }
        assert_eq!(results(&s), vec![(Destination::Closed(0), path.as_path())]);
    }
    #[test]
    fn fuzzy_fallback_matches_ordered_subsequences() {
        let mut s = State::empty();
        s.docs.push(State::make_doc(
            0,
            Some(PathBuf::from("/work/quarterly_report.pdf")),
            String::new(),
            Kind::Pdf,
        ));
        s.docs.push(State::make_doc(
            1,
            Some(PathBuf::from("/work/notes.md")),
            String::new(),
            Kind::Text,
        ));
        s.switcher = Some(Switcher {
            query: TextEdit::new("qrep"),
            cursor: 0,
        });
        let items = results(&s);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, Destination::Open(0));
    }
    #[test]
    fn initial_cursor_tracks_active_doc_across_unlisted_tabs() {
        let mut s = State::empty();
        // Tab 0 has no path (e.g. a remote stream) and is excluded from results.
        s.docs
            .push(State::make_doc(10, None, "stream".into(), Kind::Video));
        s.docs.push(State::make_doc(
            11,
            Some(PathBuf::from("/work/a.pdf")),
            String::new(),
            Kind::Pdf,
        ));
        s.docs.push(State::make_doc(
            12,
            Some(PathBuf::from("/work/b.pdf")),
            String::new(),
            Kind::Pdf,
        ));
        s.active = Some(2);
        let mut tx = Tx::default();
        show(&mut s, &mut tx);
        assert_eq!(s.switcher.as_ref().unwrap().cursor, 1);
    }
    #[test]
    fn move_cursor_wraps_arrows_and_clamps_page_steps() {
        assert_eq!(move_cursor(0, 0, &Key::Down), None);
        assert_eq!(move_cursor(0, 10, &Key::Up), Some(9));
        assert_eq!(move_cursor(9, 10, &Key::Down), Some(0));
        assert_eq!(move_cursor(99, 4, &Key::Down), Some(0));
        assert_eq!(move_cursor(2, 10, &Key::PageDown), Some(8));
        assert_eq!(move_cursor(8, 10, &Key::PageDown), Some(9));
        assert_eq!(move_cursor(3, 10, &Key::PageUp), Some(0));
        assert_eq!(move_cursor(9, 10, &Key::PageUp), Some(3));
    }
    #[test]
    fn merged_match_ranges_deduplicates_overlaps_and_handles_unicode() {
        assert_eq!(
            merged_match_ranges("report.pdf", &["pdf", "df", "pdf", ""]),
            vec![(7, 10)]
        );
        assert_eq!(
            merged_match_ranges("ababa", &["aba"]),
            vec![(0, 3)]
        );
        // 'İ' is 2 bytes in UTF-8 and lowercases to "i\u{307}" (3 bytes).
        assert_eq!(
            merged_match_ranges("İstanbul", &["i\u{307}s"]),
            vec![(0, 3)]
        );
        assert!(merged_match_ranges("notes.md", &["zzz"]).is_empty());
    }
    #[test]
    fn dialog_layout_clamps_narrow_and_short_windows() {
        let (w, top, max_h, parent_w) = dialog_layout(1280., 800.);
        assert_eq!(w, 526.);
        assert_eq!(top, 136.);
        assert_eq!(max_h, 384.);
        assert_eq!(parent_w, 148.);

        let (narrow_w, _, _, narrow_parent) = dialog_layout(320., 600.);
        assert_eq!(narrow_w, 296.);
        assert!(narrow_parent < 148. && narrow_parent >= 80.);

        let (tiny_w, short_top, short_max_h, _) = dialog_layout(48., 220.);
        assert!(tiny_w >= 0.);
        assert!(short_top < 30.);
        assert!(short_max_h >= 44.);
    }
}
