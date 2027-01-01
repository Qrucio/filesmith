//! Markdown stays plain source through undo, preview and save. The read-only
//! rendering is disposable and never participates in the document history.
mod slash;
mod visual;
use super::*;
use pulldown_cmark::{Event, Tag, TagEnd, html};

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) enum Mode {
    #[default]
    Write,
    Source,
    Split,
    Preview,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Markdown {
    pub mode: Mode,
    pub rendered: Option<TextEdit>,
    visual: visual::Visual,
    pub(super) slash: slash::SlashState,
    spans: Vec<(std::ops::Range<usize>, Kind)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Heading(u8),
    Link,
    Image,
    Code,
    InlineCode,
    Bold,
    Italic,
    Strike,
    Quote,
    Rule,
}

impl Mode {
    pub(super) fn needs_preview(self) -> bool {
        matches!(self, Self::Preview | Self::Split)
    }
}

impl Markdown {
    pub fn update(&mut self, source: &str) {
        self.rendered = self.mode.needs_preview().then(|| render(source));
        self.spans.clear();
        self.visual = visual::Visual::default();
        if source.len() > MAX_HIGHLIGHT_BYTES {
            return;
        }
        for (event, range) in writing::markdown(source).into_offset_iter() {
            if let Some(kind) = self.visual.parse(source, &event, range.clone()) {
                self.spans.push((range, kind));
            }
        }
    }

    pub(super) fn decorate(&self, editor: El, te: &TextEdit, t: &Theme, scale: f32) -> El {
        self.visual.decorate(editor, te, t, &self.spans, scale)
    }

    pub(super) fn snap_caret(&self, te: &mut TextEdit) {
        if self.mode == Mode::Write {
            self.visual.snap_caret(te);
        }
    }

    pub(super) fn in_code(&self, pos: usize) -> bool {
        self.spans
            .iter()
            .any(|(r, kind)| matches!(kind, Kind::Code | Kind::InlineCode) && r.contains(&pos.saturating_sub(1)))
    }

    pub(super) fn slash_menu(
        &self,
        s: &State,
        id: u64,
        te: &TextEdit,
        t: &Theme,
        body_w: f32,
        height: f32,
        inset: f32,
    ) -> Option<El> {
        slash::menu(s, id, te, self, t, body_w, height, inset)
    }

    pub(super) fn sync_slash(&mut self, te: &TextEdit) {
        let in_code = self.in_code(te.focus);
        self.slash.sync(te, in_code);
    }

    pub fn highlights(&self, t: &Theme) -> impl Iterator<Item = rune::TextHighlight> {
        self.spans.iter().map(move |(r, k)| {
            let fg = match k {
                Kind::Heading(_) => t.accent,
                Kind::Link | Kind::Image => color(if t.light { "#235db1" } else { "#94bcff" }),
                Kind::Code | Kind::InlineCode => color(if t.light { "#12664f" } else { "#8ed7c1" }),
                Kind::Rule => t.soft,
                _ => color(if t.light { "#7840a9" } else { "#d9b5fa" }),
            };
            rune::TextHighlight::new(r.clone(), Color::TRANSPARENT)
                .color(fg)
                .pad(0.)
                .vpad(0.)
        })
    }
}

pub(super) fn render(source: &str) -> TextEdit {
    let mut out = String::new();
    // An empty paragraph gives major sections a full baseline of breathing
    // room. Preserve tight spacing within a list or table.
    let mut depth = 0usize;
    let mut started = false;
    let mut after_heading = false;
    let spaced = writing::markdown(source).flat_map(|event| {
        let mut pad = false;
        match &event {
            Event::Start(tag) => {
                if depth == 0 {
                    pad = started
                        && !after_heading
                        && matches!(
                            tag,
                            Tag::Paragraph
                                | Tag::Table(_)
                                | Tag::Heading { .. }
                                | Tag::BlockQuote(_)
                                | Tag::List(_)
                                | Tag::CodeBlock(_)
                        );
                    after_heading = matches!(tag, Tag::Heading { .. });
                    started = true;
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        pad.then_some(Event::Html("<p>&nbsp;</p>".into()))
            .into_iter()
            .chain(std::iter::once(event))
    });
    // Rune doesn't implement HTML table or checkbox widgets. Keep row and
    // column boundaries visible as text, including during selection/copy.
    let mut first_cell = true;
    let events = spaced.filter_map(|e| {
        Some(match e {
            Event::TaskListMarker(done) => Event::Text(if done { "☑ " } else { "☐ " }.into()),
            Event::Start(Tag::Table(_)) | Event::End(TagEnd::Table | TagEnd::TableCell) => {
                return None;
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                first_cell = true;
                Event::Start(Tag::Paragraph)
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => Event::End(TagEnd::Paragraph),
            Event::Start(Tag::TableCell) => {
                if first_cell {
                    first_cell = false;
                    return None;
                }
                Event::Text("  |  ".into())
            }
            Event::Start(Tag::Image { .. }) => Event::Text("Image: ".into()),
            Event::End(TagEnd::Image) => return None,
            other => other,
        })
    });
    html::push_html(&mut out, events);
    let mut preview = TextEdit::from_html(&out).rich();
    preview.set_caret(0);
    preview
}

pub(crate) fn toggle_markdown(s: &mut State, tx: &mut Tx) {
    let current = s
        .doc()
        .and_then(|d| d.text_meta.as_ref())
        .map(|m| m.markdown.mode);
    switch(
        s,
        tx,
        if current == Some(Mode::Preview) {
            Mode::Write
        } else {
            Mode::Preview
        },
    );
}
fn switch(s: &mut State, tx: &mut Tx, mode: Mode) {
    let Some(d) = s.doc_mut() else { return };
    let (Some(te), Some(meta)) = (&mut d.body, &mut d.text_meta) else {
        return;
    };
    if meta.format != TextFormat::Markdown
        || meta.history_preview.is_some()
        || mode == meta.markdown.mode
    {
        return;
    }
    meta.matches.take();
    meta.markdown.mode = mode;
    meta.markdown.slash.reset_anchor();
    if mode == Mode::Write {
        meta.markdown.snap_caret(te);
    }
    if !mode.needs_preview() {
        meta.markdown.rendered = None;
    } else if meta.markdown.rendered.is_none() {
        meta.markdown.rendered = Some(render(&te.text));
    }
    tx.focus(format!("doc-body-{}", d.id), false);
    tx.instant();
}

pub(super) fn toolbar(
    mut bar: El,
    icons: &Icons,
    t: &Theme,
    meta: &TextMeta,
    d: &Doc,
    w: f32,
) -> El {
    let id = d.id;
    let history = meta.history_preview.is_some();
    let mode = if history || (meta.markdown.mode == Mode::Split && (w < 960. || meta.history_open))
    {
        Mode::Source
    } else {
        meta.markdown.mode
    };
    let mut modes = row().center_y().gap(2.).padding(3.).radius(8.).fill(t.bg);
    for (target, label, key, width) in [
        (Mode::Write, "Visual", "md-write", 58.),
        (Mode::Source, "Source", "md-source", 62.),
        (Mode::Split, "Split", "md-split", 48.),
        (Mode::Preview, "Preview", "md-preview", 68.),
    ] {
        if target == Mode::Split && (w < 960. || meta.history_open) {
            continue;
        }
        let selected = mode == target;
        modes = modes.child(
            row()
                .key(key)
                .label(label)
                .role("button")
                .checked(selected)
                .help_delay(0.75)
                .help(match target {
                    Mode::Write => "Edit formatted Markdown",
                    Mode::Source => "Edit Markdown source",
                    Mode::Split => "Write and preview side by side",
                    Mode::Preview => "Toggle preview (Ctrl+Shift+P)",
                })
                .focusable(true)
                .cursor(Cursor::Pointer)
                .keeps_text_selection()
                .size(width, 26.)
                .center()
                .radius(6.)
                .fill(if selected {
                    t.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(if selected { t.active_bg } else { t.hover })
                .press_scale(0.97)
                .press_motion(ui::ease(0.08), ui::ease(0.13))
                .child(t.label(label, 13., 500., if selected { t.ink } else { t.soft }))
                .on_press(move |s: &mut State, tx: &mut Tx| switch(s, tx, target)),
        );
    }
    if history {
        return bar.child(t.label("Markdown", 13., 500., t.muted));
    }
    bar = bar.child(modes);
    if mode == Mode::Preview {
        return bar;
    }
    bar = bar
        .child(el().w(4.))
        .child(t.vdivider(16.))
        .child(el().w(4.));
    for (key, hint, glyph, icon, command, min) in [
        ("fmt-h1", "Heading 1", "H1", None, Action::Prefix("# "), 0.),
        ("fmt-h2", "Heading 2", "H2", None, Action::Prefix("## "), 0.),
        (
            "fmt-h3",
            "Heading 3",
            "H3",
            None,
            Action::Prefix("### "),
            840.,
        ),
        (
            "fmt-bold",
            "Bold (Ctrl+B)",
            "B",
            None,
            Action::Wrap("**"),
            0.,
        ),
        (
            "fmt-italic",
            "Italic (Ctrl+I)",
            "I",
            None,
            Action::Wrap("*"),
            0.,
        ),
        (
            "fmt-strike",
            "Strikethrough",
            "S",
            None,
            Action::Wrap("~~"),
            870.,
        ),
        (
            "fmt-code",
            "Inline code",
            "",
            Some(&icons.code),
            Action::Wrap("`"),
            0.,
        ),
        (
            "fmt-link",
            "Insert link",
            "",
            Some(&icons.link),
            Action::Link,
            0.,
        ),
        (
            "fmt-bullet",
            "Bulleted list",
            "",
            Some(&icons.list),
            Action::Prefix("- "),
            0.,
        ),
        (
            "fmt-number",
            "Ordered list",
            "",
            Some(&icons.list_ordered),
            Action::Prefix("1. "),
            720.,
        ),
        (
            "fmt-quote",
            "Quote",
            "",
            Some(&icons.quote),
            Action::Prefix("> "),
            750.,
        ),
        (
            "fmt-fence",
            "Code block",
            "",
            Some(&icons.code_block),
            Action::Fence,
            790.,
        ),
    ] {
        if w < min
            || (w < 740. && matches!(key, "fmt-code" | "fmt-link" | "fmt-bullet"))
            || (w < 690. && key == "fmt-h2")
        {
            continue;
        }
        let active = d
            .body
            .as_ref()
            .is_some_and(|te| meta.markdown.visual.active(te, command));
        if matches!(key, "fmt-bold" | "fmt-bullet") {
            bar = bar.child(t.vdivider(16.));
        }
        let btn = if let Some(px) = icon {
            icon_tool(t, key, hint, px, active, true).keeps_text_selection()
        } else {
            format_btn(
                t,
                key,
                hint,
                glyph,
                if glyph == "B" { 700. } else { 500. },
                13.,
                active,
                true,
            )
        };
        bar = bar.child(
            btn.on_press(move |s: &mut State, tx: &mut Tx| format_selection(s, id, tx, command)),
        );
    }
    bar
}

#[derive(Clone, Copy)]
enum Action {
    Wrap(&'static str),
    Prefix(&'static str),
    Link,
    Fence,
}

fn format_selection(s: &mut State, id: u64, tx: &mut Tx, action: Action) {
    let Some(d) = s.doc_mut().filter(|d| d.id == id) else {
        return;
    };
    let (Some(te), Some(meta)) = (&mut d.body, &d.text_meta) else {
        return;
    };
    if meta.history_preview.is_some() {
        return;
    }
    if meta.markdown.mode == Mode::Write {
        meta.markdown.visual.format(te, action);
    } else {
        apply(te, action);
    }
    mark_dirty(s, id);
    tx.focus(format!("doc-body-{id}"), false);
}

fn apply(te: &mut TextEdit, action: Action) {
    let (a, b) = te.range();
    let selected = te.selected().to_owned();
    match action {
        Action::Wrap(token) => {
            let n = token.len();
            if te.text[..a].ends_with(token) && te.text[b..].starts_with(token) {
                te.set_selection(a - n, b + n);
                te.insert(&selected);
                te.set_selection(a - n, b - n);
            } else if selected.len() >= 2 * n
                && selected.starts_with(token)
                && selected.ends_with(token)
            {
                te.insert(&selected[n..selected.len() - n]);
                te.set_selection(a, b - 2 * n);
            } else {
                te.insert(&format!("{token}{selected}{token}"));
                te.set_selection(a + n, b + n);
            }
        }
        Action::Link => {
            let label = if selected.is_empty() {
                "link"
            } else {
                &selected
            };
            te.insert(&format!("[{label}](https://)"));
            if selected.is_empty() {
                te.set_selection(a + 1, a + 5);
            } else {
                te.set_selection(b + 3, b + 11);
            }
        }
        Action::Prefix(_) | Action::Fence => {
            let start = te.text[..a].rfind('\n').map_or(0, |n| n + 1);
            let last = if selected.ends_with('\n') { b - 1 } else { b };
            let end = te.text[last..]
                .find('\n')
                .map_or(te.text.len(), |n| last + n);
            let lines = &te.text[start..end];
            let replacement = if let Action::Prefix(prefix) = action {
                let ordered_len = |line: &str| {
                    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
                    if digits == 0 || digits > 9 {
                        return None;
                    }
                    let rest = &line[digits..];
                    (rest.starts_with(". ") || rest.starts_with(") ")).then_some(digits + 2)
                };
                let strip = if prefix == "1. " {
                    lines.split('\n').all(|line| ordered_len(line).is_some())
                } else {
                    lines.split('\n').all(|line| line.starts_with(prefix))
                };
                lines
                    .split('\n')
                    .enumerate()
                    .map(|(i, line)| {
                        if strip {
                            let n = if prefix == "1. " {
                                ordered_len(line).unwrap()
                            } else {
                                prefix.len()
                            };
                            return line[n..].to_owned();
                        }
                        if prefix.starts_with('#') {
                            let short = line.trim_start_matches('#');
                            if short.len() != line.len()
                                && let Some(title) = short.strip_prefix(' ')
                            {
                                return format!("{prefix}{title}");
                            }
                        }
                        if prefix == "1. " {
                            format!("{}. {line}", i + 1)
                        } else {
                            format!("{prefix}{line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                let fence = "`"
                    .repeat(3.max(lines.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1));
                format!("{fence}\n{lines}\n{fence}")
            };
            te.set_selection(start, end);
            te.insert(&replacement);
            if a == b {
                te.set_caret(if matches!(action, Action::Fence) {
                    start + (replacement.len() - (end - start)) / 2
                } else {
                    (a + replacement.len())
                        .saturating_sub(end - start)
                        .max(start)
                });
            } else {
                te.set_selection(start, start + replacement.len())
            }
        }
    }
}

pub(super) fn editor_keys(editor: El, id: u64) -> El {
    editor
        .on_input_press(move |s: &mut State, press, tx| {
            if press.clicks() != 1 {
                return false;
            }
            let Some(byte) = press.glyph_offset() else {
                return false;
            };
            let mods = press.mods();
            if (mods.ctrl || mods.cmd) && !mods.alt {
                let url = s.doc().filter(|d| d.id == id).and_then(|d| {
                    let meta = d.text_meta.as_ref()?;
                    (meta.markdown.mode == Mode::Write)
                        .then(|| meta.markdown.visual.link_url_at(byte))
                        .flatten()
                });
                if let Some(url) = url {
                    if let Err(err) = tx.open_url(&url) {
                        s.message = format!("Could not open link: {err}");
                    }
                    return true;
                }
                return false;
            }
            if mods.cmd || mods.ctrl || mods.alt {
                return false;
            }
            let toggled = s
                .doc_mut()
                .filter(|d| d.id == id)
                .is_some_and(|d| {
                    if let (Some(te), Some(meta)) = (&mut d.body, &d.text_meta)
                        && meta.history_preview.is_none()
                        && meta.markdown.mode == Mode::Write
                    {
                        meta.markdown.visual.toggle_task_at(te, byte)
                    } else {
                        false
                    }
                });
            if toggled {
                mark_dirty(s, id);
                return true;
            }
            false
        })
        .on_input_key(move |s: &mut State, ev, tx| {
        let key_name = format!("doc-body-{id}");
        let caret_rect = tx.input_caret(&key_name);
        let is_slash = matches!(&ev.key, Key::Text(t) if t.as_str() == "/");
        if let Some(d) = s.doc_mut().filter(|d| d.id == id)
            && let (Some(te), Some(meta)) = (&mut d.body, &mut d.text_meta)
            && meta.history_preview.is_none()
        {
            meta.markdown.slash.capture_caret(caret_rect, is_slash);
            let in_code = meta.markdown.in_code(te.focus);
            match meta.markdown.slash.handle_key(te, in_code, ev) {
                slash::KeyResult::Handled => return true,
                slash::KeyResult::Executed => {
                    mark_dirty(s, id);
                    return true;
                }
                slash::KeyResult::Ignored => {}
            }
        }
        if ev.key == Key::Tab && !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt {
            let indented = s.doc_mut().filter(|d| d.id == id).is_some_and(|d| {
                if let (Some(te), Some(meta)) = (&mut d.body, &d.text_meta)
                    && meta.history_preview.is_none()
                    && !meta.markdown.in_code(te.focus)
                {
                    indent_markdown_list(te, ev.mods.shift)
                } else {
                    false
                }
            });
            if indented {
                mark_dirty(s, id);
                return true;
            }
            return false;
        }
        if !ev.mods.ctrl
            && !ev.mods.cmd
            && !ev.mods.alt
            && let Key::Text(text) = &ev.key
            && let Some((open, close)) = wrap_pair(text.as_str())
        {
            let wrapped = s.doc_mut().filter(|d| d.id == id).is_some_and(|d| {
                if let (Some(te), Some(meta)) = (&mut d.body, &d.text_meta)
                    && meta.history_preview.is_none()
                    && te.anchor != te.focus
                {
                    wrap_selection(te, open, close);
                    true
                } else {
                    false
                }
            });
            if wrapped {
                mark_dirty(s, id);
                return true;
            }
        }
        if matches!(ev.key, Key::Enter)
            && !ev.mods.shift
            && !ev.mods.cmd
            && !ev.mods.alt
            && !ev.mods.ctrl
        {
            if let Some(d) = s.doc_mut().filter(|d| d.id == id)
                && let (Some(te), Some(meta)) = (&mut d.body, &mut d.text_meta)
                && !meta.markdown.in_code(te.focus)
                && continue_line(te)
            {
                mark_dirty(s, id);
                return true;
            }
            return false;
        }

        let action = match ev.key {
            Key::Command('b') => Action::Wrap("**"),
            Key::Command('i') => Action::Wrap("*"),
            _ => return false,
        };
        format_selection(s, id, tx, action);
        true
    })
}

fn wrap_pair(ch: &str) -> Option<(&'static str, &'static str)> {
    match ch {
        "*" => Some(("*", "*")),
        "`" => Some(("`", "`")),
        "~" => Some(("~", "~")),
        "(" => Some(("(", ")")),
        "[" => Some(("[", "]")),
        "\"" => Some(("\"", "\"")),
        _ => None,
    }
}

fn wrap_selection(te: &mut TextEdit, open: &str, close: &str) {
    let (a, b) = te.range();
    let selected = te.selected().to_owned();
    te.insert(&format!("{open}{selected}{close}"));
    te.set_selection(a + open.len(), b + open.len());
}

fn is_list_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || visual::is_ordered_marker(trimmed).is_some()
}

fn indent_markdown_list(te: &mut TextEdit, dedent: bool) -> bool {
    let (a, b) = te.range();
    let start = te.text[..a].rfind('\n').map_or(0, |n| n + 1);
    let last = if b > a && te.text.as_bytes().get(b - 1) == Some(&b'\n') {
        b - 1
    } else {
        b
    };
    let end = te.text[last..]
        .find('\n')
        .map_or(te.text.len(), |n| last + n);
    let block = &te.text[start..end];
    if !block.contains('\n') && !is_list_line(block) {
        return false;
    }
    indent_block(te, "  ", dedent);
    true
}

// Continue list markers at the end of a line. Enter again on the empty item
// exits the list. Shift+Enter always inserts a literal line break.
fn continue_line(te: &mut TextEdit) -> bool {
    let (a, b) = te.range();
    if a != b || !matches!(te.text.as_bytes().get(a), None | Some(b'\n')) {
        return false;
    }
    let start = te.text[..a].rfind('\n').map_or(0, |n| n + 1);
    let line = &te.text[start..a];
    let trimmed = line.trim_start();
    let indent = &line[..line.len() - trimmed.len()];
    let Some((marker, rest)) = trimmed.split_once(' ') else {
        return false;
    };
    let mut next = match marker {
        "-" | "+" | "*" | ">" => marker.to_owned(),
        _ => {
            let Some(number) = marker
                .strip_suffix('.')
                .filter(|n| n.len() <= 9)
                .and_then(|n| n.parse::<u32>().ok())
            else {
                return false;
            };
            format!("{}.", number + 1)
        }
    };
    let empty_task = matches!(rest, "[ ]" | "[x]" | "[X]");
    let task = empty_task
        || rest.starts_with("[ ] ")
        || rest.starts_with("[x] ")
        || rest.starts_with("[X] ");
    if task {
        next.push_str(" [ ]");
    }
    if rest.trim().is_empty()
        || empty_task
        || (task && rest.get(4..).is_some_and(|r| r.trim().is_empty()))
    {
        te.set_selection(start, a);
        te.insert("");
    } else {
        te.insert(&format!("\n{indent}{next} "));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup_selection_and_undo() {
        let mut te = TextEdit::new("Café 日本語");
        te.set_selection(6, te.text.len());
        apply(&mut te, Action::Wrap("**"));
        assert_eq!(te.text, "Café **日本語**");
        assert_eq!(te.selected(), "日本語");
        apply(&mut te, Action::Wrap("**"));
        assert_eq!(te.text, "Café 日本語");
        te.undo();
        assert_eq!(te.text, "Café **日本語**");
        let mut te = TextEdit::new("one\ntwo");
        te.set_selection(0, te.text.len());
        apply(&mut te, Action::Prefix("1. "));
        assert_eq!(te.text, "1. one\n2. two");
        apply(&mut te, Action::Prefix("1. "));
        assert_eq!(te.text, "one\ntwo");
        let mut te = TextEdit::new("1. alpha\n1. beta");
        te.set_selection(0, te.text.len());
        apply(&mut te, Action::Prefix("1. "));
        assert_eq!(te.text, "alpha\nbeta");
    }

    #[test]
    fn lists_continue_and_exit() {
        for (line, expected) in [
            ("9. apple", "10. "),
            ("  - [x] pear", "  - [ ] "),
            ("> quote", "> "),
        ] {
            let mut te = TextEdit::new(line);
            te.set_caret(line.len());
            assert!(continue_line(&mut te));
            assert_eq!(te.text, format!("{line}\n{expected}"));
            assert!(continue_line(&mut te));
            assert_eq!(te.text, format!("{line}\n"));
        }
        for empty in ["- [ ]", "- [x]", "- [X]", "  - [ ]"] {
            let mut te = TextEdit::new(empty);
            te.set_caret(empty.len());
            assert!(continue_line(&mut te));
            assert_eq!(te.text, "");
        }
    }

    #[test]
    fn smart_wrap_and_list_indent() {
        let mut te = TextEdit::new("hello world");
        te.set_selection(6, 11);
        wrap_selection(&mut te, "(", ")");
        assert_eq!(te.text, "hello (world)");
        assert_eq!(te.selected(), "world");
        te.undo();
        assert_eq!(te.text, "hello world");

        let mut te = TextEdit::new("- item");
        te.set_caret(3);
        assert!(indent_markdown_list(&mut te, false));
        assert_eq!(te.text, "  - item");
        assert_eq!(te.focus, 5);
        assert!(indent_markdown_list(&mut te, true));
        assert_eq!(te.text, "- item");
        assert_eq!(te.focus, 3);

        let mut te = TextEdit::new("plain");
        te.set_caret(2);
        assert!(!indent_markdown_list(&mut te, false));
    }

    #[test]
    fn paragraphs_keep_spacing_and_table_rows_remain_together() {
        let edit = render("First.\n\nSecond.\n\n|A|B|\n|-|-|\n|1|2|");
        let lines: Vec<_> = edit.text.lines().collect();
        assert_eq!(lines[0], "First.");
        assert!(lines[1].trim().is_empty());
        assert_eq!(lines[2], "Second.");
        assert!(edit.text.contains("A | B\n1 | 2"));
    }

    #[test]
    fn preview_never_rewrites_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Journal.mdown");
        let raw = "# Café\r\n\r\n- [ ] alpha  \r\n- [x] beta\r\n\r\n| A | B |\r\n|---|---|\r\n| 水 | 10 |\r\n\r\n```rust\r\n  1 < 2\r\n```\r\n";
        fs::write(&path, raw).unwrap();
        let loaded = writing::read_text(&path, "mdown").unwrap();
        assert_eq!(loaded.format, TextFormat::Markdown);
        let mut meta = TextMeta::from_loaded(&loaded);
        meta.markdown.mode = Mode::Split;
        meta.refresh_code(&loaded.content);
        let te = meta.markdown.rendered.as_ref().unwrap();
        assert!(te.text.contains("水 | 10") && te.text.contains("☑ beta"));
        assert_eq!(
            writing::serialize_for_save(meta.format, &loaded.content, "", meta.crlf, None),
            raw
        );
        meta.refresh_code("edited");
        assert!(meta.dirty);
        meta.refresh_code(&loaded.content);
        assert!(!meta.dirty);
    }
}
