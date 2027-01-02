//! Editable plain-text, Markdown, HTML, and DOCX view with formatting, atomic saving,
//! and local version history.
mod markdown;
use super::*;
use crate::explorer::{self, SIDEBAR_W as EXPLORER_W};
use crate::history::{self, VersionEntry};
use crate::syntax::{self, Lang, Token};
use crate::writing::{self, TextFormat};
pub(crate) use markdown::toggle_markdown;
use rune::edit::{Block, Mark, RichStyle};
use std::fs;

const SAVE_FEEDBACK: rune::WakeKey = rune::WakeKey::new(3);
const TOOLBAR_H: f32 = 44.;
const HISTORY_W: f32 = 276.;
const CODE_LINE_H: f32 = 22.;
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;

// A workspace remembers where the user was, never text or selections that
// could be replaced accidentally on the first keystroke after reopening.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    mode: markdown::Mode,
    explorer_hidden: bool,
    caret: usize,
    positions: [[f32; 2]; 2],
}

impl Preferences {
    pub(crate) fn capture(d: &Doc) -> Self {
        Self {
            mode: d
                .text_meta
                .as_ref()
                .map(|meta| meta.markdown.mode)
                .unwrap_or_default(),
            explorer_hidden: d.explorer_open == Some(false),
            caret: d.body.as_ref().map_or(0, |te| te.focus),
            positions: if let Some(doc) = &d.large_doc {
                [[0., doc.scroll_y], [0.; 2]]
            } else {
                d.text_meta
                    .as_ref()
                    .map_or([[0.; 2]; 2], |meta| meta.positions)
            },
        }
    }

    pub(crate) fn apply(&self, d: &mut Doc) {
        // The narrow window's overlay is temporary. Let the window decide
        // whether to dock the tree unless it was explicitly collapsed.
        if self.explorer_hidden && d.explorer.is_some() {
            d.explorer_open = Some(false);
        }
        if let Some(doc) = &mut d.large_doc {
            doc.scroll_y = self.positions[0][1].max(0.);
            return;
        }
        let (Some(meta), Some(edit)) = (&mut d.text_meta, &mut d.body) else {
            return;
        };
        // Rune clamps the saved byte index to a valid boundary after external edits.
        edit.set_caret(self.caret);
        meta.positions = self.positions.map(|xy| xy.map(|v| v.max(0.)));
        if meta.format == TextFormat::Markdown {
            meta.markdown.mode = self.mode;
            meta.markdown.rendered = self
                .mode
                .needs_preview()
                .then(|| markdown::render(&edit.text));
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryPreview {
    id: String,
    label: String,
    raw: String,
    edit: TextEdit,
}

#[derive(Clone, Debug)]
pub(crate) struct TextMeta {
    pub format: TextFormat,
    pub dirty: bool,
    markdown: markdown::Markdown,
    pub svg: Option<crate::svg_preview::SvgState>,
    positions: [[f32; 2]; 2],
    match_idx: usize,
    matches: std::cell::OnceCell<Vec<std::ops::Range<usize>>>,
    pub(super) baseline: Option<Arc<str>>,
    pub crlf: bool,
    pub html_shell: Option<(String, String)>,
    pub history_open: bool,
    pub versions: Vec<VersionEntry>,
    pub history_preview: Option<HistoryPreview>,
    pub tokens: Vec<Token>,
    pub gutter_lines: usize,
}

fn compute_tokens(format: TextFormat, text: &str) -> Vec<Token> {
    if let Some(lang) = format.lang()
        && text.len() <= MAX_HIGHLIGHT_BYTES
    {
        syntax::highlight(text, lang)
    } else {
        Vec::new()
    }
}

impl TextMeta {
    pub(crate) fn from_loaded(loaded: &writing::LoadedText) -> Self {
        let lines = line_count(&loaded.content);
        let mut markdown = markdown::Markdown::default();
        if loaded.format == TextFormat::Markdown {
            markdown.update(&loaded.content);
        }
        Self {
            markdown,
            svg: None,
            positions: [[0.; 2]; 2],
            match_idx: 0,
            matches: Default::default(),
            baseline: (loaded.format != TextFormat::Docx)
                .then(|| Arc::from(loaded.content.as_str())),
            format: loaded.format,
            dirty: false,
            crlf: loaded.crlf,
            html_shell: loaded.html_shell.clone(),
            history_open: false,
            versions: Vec::new(),
            history_preview: None,
            tokens: compute_tokens(loaded.format, &loaded.content),
            gutter_lines: lines,
        }
    }

    pub(crate) fn enable_svg(&mut self, source: &str) {
        self.svg = Some(crate::svg_preview::SvgState::new(source));
    }

    pub(crate) fn refresh_code(&mut self, text: &str) {
        self.matches.take();
        if !self.format.is_rich()
            && let Some(saved) = self.baseline.as_deref()
        {
            self.dirty = text != saved;
        }
        if self.format == TextFormat::Markdown {
            self.markdown.update(text);
        }
        if let Some(svg) = self.svg.as_mut() {
            svg.refresh(text);
        }
        if self.format.lang().is_none() {
            return;
        }
        self.tokens = compute_tokens(self.format, text);
        let lines = line_count(text);
        if lines != self.gutter_lines {
            self.gutter_lines = lines;
        }
    }
}

pub(crate) fn build_edit(loaded: &writing::LoadedText) -> TextEdit {
    build_edit_parts(loaded.format, &loaded.content)
}

pub(crate) fn snap_visual_caret(d: &mut Doc) {
    if let (Some(te), Some(meta)) = (&mut d.body, &d.text_meta)
        && meta.format == TextFormat::Markdown
    {
        meta.markdown.snap_caret(te);
    }
}

fn build_edit_parts(format: TextFormat, content: &str) -> TextEdit {
    let mut edit = match format {
        TextFormat::Plain | TextFormat::Code(_) | TextFormat::Markdown => TextEdit::new(content),
        TextFormat::Html | TextFormat::Docx => TextEdit::from_html(content).rich(),
    }
    .with_return_inserts_newline(true)
    .with_line_home_end(true);
    // A fresh document starts at the top even when focused on mount.
    edit.set_caret(0);
    edit
}

fn build_edit_from_saved(format: TextFormat, raw: &str) -> (TextEdit, Option<(String, String)>) {
    match format {
        TextFormat::Plain | TextFormat::Code(_) | TextFormat::Markdown => {
            let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
            (build_edit_parts(format, &normalized), None)
        }
        TextFormat::Html => {
            let (body, shell) = writing::split_html_body(raw);
            (build_edit_parts(format, &body), shell)
        }
        TextFormat::Docx => (build_edit_parts(format, raw), None),
    }
}

pub(crate) fn find_bar(
    d: &Doc,
    t: &Theme,
    ic: &Icons,
    width: f32,
    status: String,
    has_hits: bool,
    changed: fn(&mut State, &mut Tx),
    jump: fn(&mut State, isize, &mut Tx),
) -> El {
    let mut bar = row()
        .key("find-bar")
        .on_escape(close_search)
        .size(width, 44.)
        .px(12.)
        .gap(4.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line)
        .child(
            row()
                .grow(1.)
                .h(32.)
                .px(10.)
                .gap(8.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .child(t.icon(&ic.search, 16., t.soft))
                .child(
                    text_input(&d.find_input, ui::sans(14., 400.).lh(20.))
                        .key("find-input")
                        .single_line()
                        .label("Find in file")
                        .placeholder("Find in file", t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit_opt(|s: &mut State| s.doc_mut().map(|d| &mut d.find_input))
                        .on_input_change(changed)
                        .on_key_preview(move |s: &mut State, ev, tx| {
                            let delta = match ev.key {
                                Key::Enter if ev.mods.shift => -1,
                                Key::Up => -1,
                                Key::Down => 1,
                                _ => return false,
                            };
                            jump(s, delta, tx);
                            true
                        })
                        .on_submit(move |s: &mut State, tx: &mut Tx| jump(s, 1, tx)),
                )
                .child(t.number(status, t.soft).key("find-counter")),
        );
    for (key, label, icon, delta) in [
        (
            "find-prev",
            "Previous match (Shift+Enter)",
            &ic.chevron_left,
            -1,
        ),
        ("find-next", "Next match (Enter)", &ic.chevron_right, 1),
    ] {
        let step = t
            .icon_btn(key, label, icon, false)
            .on_press(move |s: &mut State, tx: &mut Tx| jump(s, delta, tx));
        bar = bar.child(if !has_hits {
            step.disabled(true).cursor(Cursor::Default).opacity(0.38)
        } else {
            step
        });
    }
    bar.child(
        t.icon_btn("find-close", "Close search (Esc)", &ic.x, false)
            .on_press(close_search),
    )
}

pub(crate) fn close_search(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut() {
        d.find_open = false;
        s.focus_document(tx);
    }
}

pub(super) fn zoom(s: &mut State, key: char, tx: &mut Tx) {
    let old = s.font_scale;
    let step = match key {
        '0' => 10.,
        '-' => old * 10. - 1.,
        _ => old * 10. + 1.,
    };
    let scale = step.round().clamp(7., 20.) / 10.;
    s.font_scale = scale;
    if let Some(d) = s.doc()
        && let Some(doc) = &d.large_doc
    {
        tx.scroll_to_instant(
            format!("large-scroll-{}", d.id),
            0.,
            doc.scroll_y * scale / old,
        );
    }
    feedback::text_zoom(s, tx);
    tx.instant();
}

pub(crate) fn open_goto(s: &mut State, tx: &mut Tx) {
    let scale = s.font_scale;
    let Some(d) = s.doc_mut() else { return };
    let cur = if let Some(ld) = &d.large_doc {
        ld.first_visible_line(scale)
    } else if let Some(meta) = d.text_meta.as_ref()
        && meta.history_preview.is_none()
        && !(meta.format == TextFormat::Markdown && meta.markdown.mode == markdown::Mode::Preview)
    {
        d.body
            .as_ref()
            .map_or(1, |te| te.line_of_byte(te.focus) + 1)
    } else {
        return;
    };
    d.find_open = false;
    let mut input = TextEdit::new(cur.to_string());
    input.set_selection(0, input.text.len());
    d.goto_input = Some(input);
    tx.focus("goto-line-input", false);
    tx.animated();
}

pub(crate) fn close_goto(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut() {
        d.goto_input = None;
        if d.body.is_some() {
            tx.focus(format!("doc-body-{}", d.id), false);
        }
        tx.animated();
    }
}

fn submit_goto(s: &mut State, tx: &mut Tx) {
    let scale = s.font_scale;
    let Some(d) = s.doc_mut() else { return };
    let id = d.id;
    let Some(input) = d.goto_input.take() else {
        return;
    };
    let parsed = input.text.trim().parse::<usize>().ok().filter(|&n| n >= 1);
    if let Some(doc) = &mut d.large_doc {
        if let Some(n) = parsed {
            doc.goto(id, n, tx);
        }
        return;
    }
    let Some(meta) = d.text_meta.as_mut() else {
        return;
    };
    let scroll_key = main_scroll_key(id, meta);
    let line_h = if meta.format.lang().is_some() {
        CODE_LINE_H
    } else if meta.format.is_rich()
        || (meta.format == TextFormat::Markdown && meta.markdown.mode == markdown::Mode::Write)
    {
        27.
    } else {
        24.
    };
    if let Some(target_line) = parsed
        && let Some(te) = d.body.as_mut()
    {
        let max_line = line_count(&te.text).max(1);
        let idx = target_line.min(max_line) - 1;
        let range = te.line_range(idx);
        te.set_caret(range.start);
        let y = (idx as f32 * line_h * scale - 80.).max(0.);
        tx.scroll_to_y(scroll_key, y);
    }
    tx.focus(format!("doc-body-{id}"), false);
}

pub(super) fn goto_bar(input: &TextEdit, t: &Theme, ic: &Icons, width: f32, total: usize) -> El {
    let total = total.max(1);
    row()
        .key("goto-bar")
        .on_escape(close_goto)
        .size(width, 44.)
        .px(12.)
        .gap(8.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line)
        .child(t.label("Go to line", 13., 500., t.muted))
        .child(
            row()
                .w(180.)
                .h(30.)
                .px(10.)
                .center_y()
                .radius(7.)
                .fill(t.field)
                .child(
                    text_input(input, ui::sans(14., 400.).lh(20.))
                        .key("goto-line-input")
                        .single_line()
                        .label("Line number")
                        .placeholder(format!("1–{total}"), t.soft)
                        .grow(1.)
                        .h(20.)
                        .color(t.ink)
                        .on_edit_opt(|s: &mut State| s.doc_mut()?.goto_input.as_mut())
                        .on_submit(submit_goto),
                ),
        )
        .child(el().grow(1.))
        .child(
            t.icon_btn("goto-close", "Close (Esc)", &ic.x, false)
                .on_press(close_goto),
        )
}

pub(crate) fn toggle_history(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Text && !d.loading) else {
        return;
    };
    let id = d.id;
    let path = d.path.clone();
    let Some(meta) = d.text_meta.as_mut() else {
        return;
    };
    if meta.history_open {
        meta.history_open = false;
        meta.matches.take();
        meta.history_preview = None;
        tx.focus(format!("doc-body-{id}"), false);
    } else {
        meta.history_open = true;
        meta.matches.take();
        meta.history_preview = None;
        if let Some(path) = path {
            meta.versions = history::list(&path);
        }
    }
    tx.animated();
}

pub(crate) fn close_history(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.doc_mut()
        && let Some(meta) = d.text_meta.as_mut()
    {
        let id = d.id;
        meta.history_open = false;
        meta.matches.take();
        meta.history_preview = None;
        tx.focus(format!("doc-body-{id}"), false);
        tx.animated();
    }
}

fn select_version(s: &mut State, id: u64, version_id: String, time_label: String) {
    let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
        return;
    };
    let (Some(path), Some(meta)) = (d.path.as_deref(), d.text_meta.as_mut()) else {
        return;
    };
    match history::load(path, &version_id) {
        Ok(raw) => {
            let (edit, _) = build_edit_from_saved(meta.format, &raw);
            meta.matches.take();
            meta.history_preview = Some(HistoryPreview {
                id: version_id,
                label: time_label,
                raw,
                edit,
            });
            s.message.clear();
        }
        Err(err) => {
            s.message = format!("Could not load version: {err}");
        }
    }
}

fn clear_preview(s: &mut State, id: u64) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
        && let Some(meta) = d.text_meta.as_mut()
    {
        meta.matches.take();
        meta.history_preview = None;
    }
}

fn serialize_doc(d: &Doc, target_format: TextFormat, shell: Option<&(String, String)>) -> String {
    let (Some(te), Some(meta)) = (d.body.as_ref(), d.text_meta.as_ref()) else {
        return String::new();
    };
    let html = if target_format.is_rich() && meta.format == TextFormat::Markdown {
        writing::markdown_to_html(&te.text)
    } else if target_format == TextFormat::Markdown && meta.format.is_rich() {
        let plain = writing::html_to_markdown(&te.to_html());
        return writing::serialize_for_save(target_format, &plain, "", meta.crlf, None);
    } else if target_format.is_rich() {
        te.to_html()
    } else {
        String::new()
    };
    writing::serialize_for_save(target_format, &te.text, &html, meta.crlf, shell)
}

fn restore_preview(s: &mut State, id: u64, tx: &mut Tx) {
    let Some(pos) = s.docs.iter().position(|d| d.id == id) else {
        return;
    };
    let (Some(path), Some(meta)) = (s.docs[pos].path.clone(), s.docs[pos].text_meta.as_ref())
    else {
        return;
    };
    let Some(preview) = meta.history_preview.clone() else {
        return;
    };
    let format = meta.format;
    let current = serialize_doc(&s.docs[pos], format, meta.html_shell.as_ref());
    if format != TextFormat::Docx {
        if let Ok(disk) = fs::read_to_string(&path) {
            history::record_baseline(&path, &disk);
        }
        if !current.is_empty() || s.docs[pos].text_meta.as_ref().is_some_and(|m| m.dirty) {
            history::record(&path, &current, "Before restore");
        }
        if let Err(err) = writing::save_atomic(&path, &preview.raw) {
            s.message = format!("Could not restore version: {err}");
            return;
        }
    } else {
        history::record(&path, &current, "Before restore");
    }
    let (edit, shell) = build_edit_from_saved(format, &preview.raw);
    let d = &mut s.docs[pos];
    d.body = Some(edit);
    if let Some(edit) = d.body.as_ref() {
        let text = edit.text.clone();
        if let Some(meta) = d.text_meta.as_mut() {
            meta.dirty = format == TextFormat::Docx;
            meta.baseline = match format {
                TextFormat::Docx => None,
                TextFormat::Html => Some(Arc::from(writing::split_html_body(&preview.raw).0.as_str())),
                _ => Some(Arc::from(text.as_str())),
            };
            if format == TextFormat::Html {
                meta.html_shell = shell;
            }
            meta.crlf = preview.raw.contains("\r\n");
            meta.matches.take();
            meta.history_preview = None;
            meta.history_open = false;
            meta.versions = history::list(&path);
            meta.refresh_code(&text);
            if format == TextFormat::Markdown
                && let Some(edit) = d.body.as_mut()
            {
                meta.markdown.snap_caret(edit);
            }
        }
    }
    if format == TextFormat::Docx {
        s.message = "Restored in editor. Save a copy to keep this version.".into();
    } else {
        s.message.clear();
    }
    tx.focus(format!("doc-body-{id}"), false);
    tx.animated();
}

fn rich_style(t: &Theme) -> RichStyle {
    if t.light {
        RichStyle {
            code_fg: None,
            code_bg: color("#0f111a0f"),
            code_block_bg: color("#0f111a08"),
            link: color("#1d4ed8"),
            quote_bar: color("#0f111a30"),
            marker: Some(t.soft),
        }
    } else {
        RichStyle {
            code_fg: None,
            code_bg: color("#ffffff16"),
            code_block_bg: color("#ffffff0c"),
            link: color("#7fa6ff"),
            quote_bar: color("#ffffff36"),
            marker: Some(t.soft),
        }
    }
}

fn mark_dirty(s: &mut State, id: u64) {
    s.save_confirmation = None;
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
        && let Some(meta) = d.text_meta.as_mut()
        && meta.history_preview.is_none()
    {
        meta.dirty = true;
        if let Some(te) = d.body.as_ref() {
            meta.refresh_code(&te.text);
            if meta.format == TextFormat::Markdown {
                meta.markdown.sync_slash(te);
            }
        }
    }
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

fn word_status(te: &TextEdit) -> String {
    let words = word_count(&te.text);
    if !te.selected().is_empty() {
        format!("{} / {words} words", word_count(te.selected()))
    } else if words == 1 {
        "1 word".into()
    } else {
        format!("{words} words")
    }
}

fn line_count(text: &str) -> usize {
    if text.is_empty() {
        1
    } else {
        text.bytes().filter(|&b| b == b'\n').count() + 1
    }
}

fn format_btn(
    t: &Theme,
    key: &'static str,
    label_txt: &'static str,
    glyph: &'static str,
    weight: f32,
    size: f32,
    active: bool,
    enabled: bool,
) -> El {
    let ink = if active && enabled {
        t.active_ink
    } else {
        t.muted
    };
    let mut mark = t.label(glyph, size, weight, ink);
    if key == "fmt-italic" {
        mark = mark.font(ui::sans(size, weight).italic());
    }
    let mut btn = row()
        .key(key)
        .label(label_txt)
        .help(label_txt)
        .help_delay(0.45)
        .role("button")
        .focusable(enabled)
        .no_focus_ring()
        .keeps_text_selection()
        .checked(active)
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .center()
        .size(28., 28.)
        .radius(6.)
        .fill(if active && enabled {
            t.active_bg
        } else {
            Color::TRANSPARENT
        })
        .child(mark);
    if matches!(key, "fmt-underline" | "fmt-strike") {
        let y = if key == "fmt-underline" { 21. } else { 14. };
        btn = btn.child(el().size(12., 1.).absolute(8., y).fill(ink));
    }
    if enabled {
        btn = btn
            .hover(if active { t.active_bg } else { t.hover })
            .press(t.line)
            .press_scale(0.95)
            .press_motion(ui::ease(0.09), ui::ease(0.16));
    } else {
        btn = btn.disabled(true).opacity(0.35);
    }
    btn
}

fn icon_tool(
    t: &Theme,
    key: &'static str,
    label_txt: &'static str,
    px: &Pixels,
    active: bool,
    enabled: bool,
) -> El {
    let mut btn = t
        .icon_btn(key, label_txt, px, active)
        .size(28., 28.)
        .radius(6.)
        .no_focus_ring();
    if !enabled {
        btn = btn.disabled(true).opacity(0.35);
    }
    btn
}

fn with_edit(s: &mut State, id: u64, tx: &mut Tx, f: impl FnOnce(&mut TextEdit)) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
        && d.text_meta
            .as_ref()
            .is_some_and(|m| m.history_preview.is_none())
        && let Some(te) = d.body.as_mut()
    {
        f(te);
        if let Some(meta) = d.text_meta.as_mut() {
            meta.dirty = true;
            meta.refresh_code(&te.text);
        }
        tx.focus(format!("doc-body-{id}"), false);
    }
}

pub(crate) fn save_to_path(
    s: &mut State,
    id: u64,
    dest: PathBuf,
    update_path: bool,
) -> std::result::Result<(), String> {
    let Some(pos) = s.docs.iter().position(|d| d.id == id) else {
        return Ok(());
    };
    let d = &s.docs[pos];
    if update_path
        && s.docs
            .iter()
            .any(|other| other.id != id && other.path.as_ref() == Some(&dest))
    {
        return Err("That file is open in another tab. Choose another name.".into());
    }
    let Some(meta) = d.text_meta.as_ref() else {
        return Ok(());
    };
    let target_format = if update_path {
        TextFormat::from_ext(&engine::extension(&dest))
    } else {
        meta.format
    };
    if update_path && target_format == TextFormat::Docx {
        return Err("Choose a Markdown, HTML or plain text extension.".into());
    }
    if !update_path
        && meta.format != TextFormat::Docx
        && dest.is_file()
        && let Some(expected) = meta.baseline.as_deref()
        && let Ok(disk) = writing::read_text(&dest, &engine::extension(&dest))
        && (disk.content != expected || (meta.crlf != disk.crlf && disk.content.contains('\n')))
    {
        return Err("File changed on disk. Use Save As to keep both versions.".into());
    }
    let keep_shell = target_format == meta.format;
    let shell = keep_shell.then_some(meta.html_shell.as_ref()).flatten();
    let payload = serialize_doc(d, target_format, shell);
    if !update_path
        && dest.is_file()
        && let Ok(previous) = fs::read_to_string(&dest)
    {
        history::record_baseline(&dest, &previous);
    }
    writing::save_atomic(&dest, &payload).map_err(|e| e.to_string())?;
    history::record(&dest, &payload, "Saved");
    let versions = history::list(&dest);
    let d = &mut s.docs[pos];
    if let Some(meta) = d.text_meta.as_mut() {
        meta.dirty = false;
        meta.versions = versions;
        if update_path {
            meta.format = target_format;
            if !keep_shell {
                meta.html_shell = None;
            }
        }
    }
    if update_path {
        d.path = Some(dest);
        d.tab_width = Default::default();
        s.tab_labels.take();
        if !keep_shell {
            let (edit, shell) = build_edit_from_saved(target_format, &payload);
            d.body = Some(edit);
            if let Some(meta) = d.text_meta.as_mut() {
                meta.html_shell = shell;
                meta.markdown = markdown::Markdown::default();
                meta.matches.take();
                meta.history_preview = None;
                meta.match_idx = 0;
            }
        }
        if let Some(meta) = d.text_meta.as_mut()
            && let Some(te) = d.body.as_ref()
        {
            if target_format.lang().is_some() {
                meta.gutter_lines = 0;
                meta.refresh_code(&te.text);
            } else {
                if target_format == TextFormat::Markdown {
                    meta.markdown.update(&te.text);
                }
                meta.tokens.clear();
                meta.gutter_lines = 0;
            }
        }
    }
    if let (Some(meta), Some(te)) = (&mut d.text_meta, &d.body) {
        meta.baseline = match target_format {
            TextFormat::Docx => None,
            TextFormat::Html => Some(Arc::from(writing::split_html_body(&payload).0.as_str())),
            _ => Some(Arc::from(te.text.as_str())),
        };
        meta.matches.take();
    }
    s.message.clear();
    Ok(())
}

fn save_with_feedback(s: &mut State, id: u64, dest: PathBuf, update_path: bool, tx: &mut Tx) {
    s.save_confirmation = None;
    let name = dest
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if let Err(err) = save_to_path(s, id, dest, update_path) {
        s.message = format!("Could not save {name}: {err}");
    } else if s.doc().is_some_and(|d| d.id == id && !d.dirty()) {
        let until = tx.clock() + 1.25;
        s.save_confirmation = Some((id, until));
        tx.wake_at_key(SAVE_FEEDBACK, until);
        tx.animated();
        // Don't fade the green label through the light unsaved background.
        tx.color_motion(rune::Spring::NONE);
    }
}

pub(crate) fn save(s: &mut State, save_as: bool, tx: &mut Tx) {
    let Some(d) = s.doc().filter(|d| d.kind() == Kind::Text && !d.loading) else {
        return;
    };
    let Some(meta) = d.text_meta.as_ref() else {
        return;
    };
    if meta.history_preview.is_some() {
        return;
    }
    let id = d.id;
    let format = meta.format;
    if !save_as
        && format != TextFormat::Docx
        && let Some(path) = d.path.clone()
    {
        save_with_feedback(s, id, path, false, tx);
        return;
    }
    let mut options = rune::FileDialogOptions::new()
        .filter("Markdown", &["md", "markdown", "mdown", "mkd"])
        .filter("HTML", &["html", "htm"])
        .filter("Plain text", &["txt"]);
    options.title = if format == TextFormat::Docx {
        "Save a copy".into()
    } else {
        "Save as".into()
    };
    if let Some(path) = d.path.as_deref() {
        options.directory = path.parent().map(|p| p.to_owned());
        options.file_name = Some(if format == TextFormat::Docx {
            format!("{}.md", file_stem_of(&path.to_path_buf()))
        } else {
            d.source_name()
        });
    }
    tx.save_file(options, move |s: &mut State, result, tx| match result {
        Ok(Some(dest)) => save_with_feedback(s, id, dest, true, tx),
        Err(err) => s.message = err.to_string(),
        _ => {}
    });
}

fn save_button(
    t: &Theme,
    ic: &Icons,
    format: TextFormat,
    dirty: bool,
    previewing: bool,
    saved: bool,
) -> El {
    let label = if saved {
        "Saved"
    } else if format == TextFormat::Docx {
        "Save copy"
    } else {
        "Save"
    };
    let help = if format == TextFormat::Docx {
        "Save a copy as Markdown, HTML, or text (Ctrl+S)"
    } else if cfg!(target_os = "macos") {
        "Save (⌘S)"
    } else {
        "Save (Ctrl+S)"
    };
    let highlighted = dirty && format != TextFormat::Docx && !previewing;
    let enabled = !previewing;
    let mut btn = row()
        .key("text-save")
        .label(label)
        .help(help)
        .help_delay(0.45)
        .role("button")
        .focusable(enabled)
        .no_focus_ring()
        .keeps_text_selection()
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .center()
        .h(28.)
        // Reserve the same hit area while the confirmation comes and goes.
        .w(if format == TextFormat::Docx {
            104.
        } else {
            78.
        })
        .radius(6.)
        .fill(if highlighted {
            t.action_bg
        } else if saved {
            color(if t.light { "#15734714" } else { "#78d4a218" })
        } else {
            Color::TRANSPARENT
        })
        .child(
            row()
                .key(if saved {
                    "save-confirmed"
                } else {
                    "save-action"
                })
                .center()
                .gap(5.)
                .transition(rune::Transition::asymmetric(
                    rune::Transition::offset(0., if saved { 4. } else { 0. })
                        .combined(rune::Transition::opacity()),
                    rune::Transition::identity(),
                ))
                .transition_motion(ui::ease(if saved { 0.18 } else { 0.12 }), ui::ease(0.0))
                .child(t.icon(
                    if saved { &ic.check } else { &ic.save },
                    if saved { 15. } else { 14. },
                    if saved {
                        t.good
                    } else if highlighted {
                        t.action_ink
                    } else {
                        t.soft
                    },
                ))
                .child(t.label(
                    label,
                    13.,
                    if highlighted || saved { 600. } else { 500. },
                    if saved {
                        t.good
                    } else if highlighted {
                        t.action_ink
                    } else {
                        t.muted
                    },
                )),
        );
    if enabled {
        btn = btn
            .hover(if highlighted { t.action_hover } else { t.hover })
            .press(t.line)
            .press_scale(0.96)
            .press_motion(ui::ease(0.09), ui::ease(0.16))
            .on_press(|s: &mut State, tx: &mut Tx| save(s, false, tx));
    } else {
        btn = btn.disabled(true).opacity(0.4);
    }
    btn
}

pub(crate) fn toggle_preview_mode(s: &mut State, tx: &mut Tx) {
    toggle_markdown(s, tx);
}

fn cycle_svg_backdrop(s: &mut State, id: u64, tx: &mut Tx) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
        && let Some(svg) = d.text_meta.as_mut().and_then(|m| m.svg.as_mut())
    {
        svg.backdrop = svg.backdrop.next();
        tx.instant();
    }
}

fn zoom_svg(
    s: &mut State,
    id: u64,
    factor: f32,
    reset: bool,
    vp: Option<crate::svg_preview::SvgViewport>,
    tx: &mut Tx,
) {
    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
        && let Some(te) = d.body.as_ref()
        && let Some(svg) = d.text_meta.as_mut().and_then(|m| m.svg.as_mut())
    {
        if reset {
            svg.reset_view();
        } else if let Some(vp) = vp {
            let target = svg.zoom * factor;
            vp.zoom_at(&mut svg.zoom, &mut svg.pan, target, vp.w * 0.5, vp.h * 0.5);
            svg.ensure_resolution(&te.text);
        } else {
            svg.zoom = (svg.zoom * factor).clamp(
                crate::svg_preview::MIN_ZOOM,
                crate::svg_preview::MAX_ZOOM,
            );
            svg.ensure_resolution(&te.text);
        }
        tx.instant();
    }
}

fn toolbar(
    s: &State,
    d: &Doc,
    te: &TextEdit,
    meta: &TextMeta,
    t: &Theme,
    width: f32,
    avail_h: f32,
) -> El {
    let ic = &s.icons;
    let id = d.id;
    let rich = meta.format.is_rich();
    let previewing = meta.history_preview.is_some();
    let editable = !previewing;
    let (can_undo, can_redo) = {
        let (u, r) = te.history_len();
        (editable && u > 0, editable && r > 0)
    };
    let mut bar = row()
        .key("text-toolbar")
        .w(width)
        .h(TOOLBAR_H)
        .px(12.)
        .gap(4.)
        .center_y()
        .fill(t.stage)
        .border_sides([0., 0., 1., 0.], t.line);

    // The dock has its own collapse control. Use the actual window width
    // here, since the editor width excludes both docked sidebars.
    let window_w = s.window_w.get();
    if d.explorer.is_some() && !d.explorer_visible(window_w) {
        bar = bar.child(
            icon_tool(
                t,
                "toggle-explorer",
                "Show files (Ctrl+Shift+E)",
                &ic.sidebar,
                false,
                true,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| explorer::toggle(s, window_w, tx)),
        );
    }
    if meta.format == TextFormat::Markdown {
        bar = markdown::toolbar(bar, ic, t, meta, d, width);
    } else if rich {
        let blk = te.active_block();
        let headings = row()
            .center_y()
            .gap(2.)
            .child(
                format_btn(
                    t,
                    "fmt-h1",
                    "Heading 1",
                    "H1",
                    600.,
                    12.,
                    blk == Block::Heading(1),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Heading(1)));
                }),
            )
            .child(
                format_btn(
                    t,
                    "fmt-h2",
                    "Heading 2",
                    "H2",
                    600.,
                    12.,
                    blk == Block::Heading(2),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Heading(2)));
                }),
            )
            .child(
                format_btn(
                    t,
                    "fmt-h3",
                    "Heading 3",
                    "H3",
                    600.,
                    12.,
                    blk == Block::Heading(3),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Heading(3)));
                }),
            );
        let mut marks = row()
            .center_y()
            .gap(2.)
            .child(
                format_btn(
                    t,
                    "fmt-bold",
                    "Bold (Ctrl+B)",
                    "B",
                    700.,
                    13.5,
                    te.has_mark(&Mark::Bold),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_mark(Mark::Bold));
                }),
            )
            .child(
                format_btn(
                    t,
                    "fmt-italic",
                    "Italic (Ctrl+I)",
                    "I",
                    500.,
                    13.5,
                    te.has_mark(&Mark::Italic),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_mark(Mark::Italic));
                }),
            );
        if meta.format.supports_underline() {
            marks = marks.child(
                format_btn(
                    t,
                    "fmt-underline",
                    "Underline (Ctrl+U)",
                    "U",
                    500.,
                    13.5,
                    te.has_mark(&Mark::Underline),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_mark(Mark::Underline));
                }),
            );
        }
        marks = marks
            .child(
                format_btn(
                    t,
                    "fmt-strike",
                    "Strikethrough",
                    "S",
                    500.,
                    13.5,
                    te.has_mark(&Mark::Strike),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_mark(Mark::Strike));
                }),
            )
            .child(
                icon_tool(
                    t,
                    "fmt-code",
                    "Inline code",
                    &ic.code,
                    te.has_mark(&Mark::Code),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_mark(Mark::Code));
                }),
            );
        let blocks = row()
            .center_y()
            .gap(2.)
            .child(
                icon_tool(
                    t,
                    "fmt-bullet",
                    "Bullet list",
                    &ic.list,
                    matches!(blk, Block::Bullet(_)),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Bullet(0)));
                }),
            )
            .child(
                icon_tool(
                    t,
                    "fmt-ordered",
                    "Numbered list",
                    &ic.list_ordered,
                    matches!(blk, Block::Numbered(_)),
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Numbered(0)));
                }),
            )
            .child(
                icon_tool(
                    t,
                    "fmt-quote",
                    "Quote",
                    &ic.quote,
                    blk == Block::Quote,
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Quote));
                }),
            )
            .child(
                icon_tool(
                    t,
                    "fmt-code-block",
                    "Code block",
                    &ic.code_block,
                    blk == Block::Code,
                    editable,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, |e| e.toggle_block(Block::Code));
                }),
            );
        bar = bar
            .child(headings)
            .child(el().w(4.))
            .child(t.vdivider(18.))
            .child(el().w(4.))
            .child(marks)
            .child(el().w(4.))
            .child(t.vdivider(18.))
            .child(el().w(4.))
            .child(blocks);
        if width >= 780. {
            bar =
                bar.child(el().w(4.))
                    .child(t.vdivider(18.))
                    .child(el().w(4.))
                    .child(
                        icon_tool(t, "txt-undo", "Undo (Ctrl+Z)", &ic.undo, false, can_undo)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                with_edit(s, id, tx, TextEdit::undo);
                            }),
                    )
                    .child(
                        icon_tool(
                            t,
                            "txt-redo",
                            "Redo (Ctrl+Shift+Z)",
                            &ic.redo,
                            false,
                            can_redo,
                        )
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            with_edit(s, id, tx, TextEdit::redo);
                        }),
                    );
        }
    } else if let Some(svg) = &meta.svg {
        let dims = svg.dims.as_deref().unwrap_or("Vector");
        let svg_vp = svg.px.as_ref().map(|(_, rw, rh)| {
            let (canvas_w, canvas_h) = svg_canvas_dims(width, avail_h, width < 640.);
            crate::svg_preview::SvgViewport {
                w: canvas_w,
                h: canvas_h,
                rw: *rw,
                rh: *rh,
                pad: 28.,
            }
        });
        bar = bar.child(t.label("SVG", 13., 600., t.ink).pl(4.));
        if width >= 760. {
            bar = bar
                .child(el().w(6.))
                .child(t.vdivider(14.))
                .child(el().w(6.))
                .child(t.number(dims, t.soft));
        }
        if width >= 440. {
            let zoomed = (svg.zoom - 1.0).abs() > 0.01;
            let pct_label = if zoomed {
                format!("{:.0}%", svg.zoom * 100.)
            } else {
                "Fit".into()
            };
            bar = bar
                .child(el().w(6.))
                .child(t.vdivider(14.))
                .child(el().w(6.));
            if width >= 600. {
                bar = bar
                    .child(
                        t.ghost_icon_label("svg-bg-toggle", svg.backdrop.label(), &ic.image, false)
                            .h(26.)
                            .help("Cycle preview backdrop (Grid / Dark / Light)")
                            .help_delay(0.45)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                cycle_svg_backdrop(s, id, tx)
                            }),
                    )
                    .child(el().w(4.));
            }
            bar = bar
                .child(
                    t.icon_btn("svg-zoom-out", "Zoom out preview (Scroll down)", &ic.minus, false)
                        .size(26., 26.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            zoom_svg(s, id, 1. / 1.25, false, svg_vp, tx)
                        }),
                )
                .child(
                    row()
                        .key("svg-zoom-reset")
                        .role("button")
                        .cursor(Cursor::ResizeEw)
                        .h(24.)
                        .min_w(42.)
                        .px(6.)
                        .center()
                        .radius(5.)
                        .fill(if zoomed {
                            t.active_bg
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover(if zoomed { t.active_bg } else { t.hover })
                        .help("Click to fit · Drag to zoom · Scroll wheel & drag on preview")
                        .click_slop(4.)
                        .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
                            let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                                return;
                            };
                            let (Some(te), Some(svg)) = (
                                d.body.as_ref(),
                                d.text_meta.as_mut().and_then(|m| m.svg.as_mut()),
                            ) else {
                                return;
                            };
                            if drag.phase == rune::Phase::Down {
                                drag.data = svg.zoom;
                                drag.data_xy = svg.pan;
                            } else if drag.cancelled() {
                                svg.zoom = drag.data;
                                svg.pan = drag.data_xy;
                            } else if drag.dx.abs() > 4. {
                                svg.zoom = drag.data;
                                svg.pan = drag.data_xy;
                                let stops = (drag.dx - drag.dx.signum() * 4.) / 96.;
                                let target = drag.data * stops.exp2();
                                if let Some(vp) = svg_vp {
                                    vp.zoom_at(
                                        &mut svg.zoom,
                                        &mut svg.pan,
                                        target,
                                        vp.w * 0.5,
                                        vp.h * 0.5,
                                    );
                                } else {
                                    svg.zoom = target.clamp(
                                        crate::svg_preview::MIN_ZOOM,
                                        crate::svg_preview::MAX_ZOOM,
                                    );
                                }
                                svg.ensure_resolution(&te.text);
                            }
                            tx.instant();
                        })
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            zoom_svg(s, id, 1.0, true, svg_vp, tx)
                        })
                        .child(t.number(
                            pct_label,
                            if zoomed { t.active_ink } else { t.muted },
                        )),
                )
                .child(
                    t.icon_btn("svg-zoom-in", "Zoom in preview (Scroll up)", &ic.plus, false)
                        .size(26., 26.)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            zoom_svg(s, id, 1.25, false, svg_vp, tx)
                        }),
                );
        }
    } else {
        let kind_label = meta.format.lang().map_or("Plain text", Lang::label);
        let detail = if !te.selected().is_empty() {
            word_status(te)
        } else if meta.format.lang().is_some() {
            let row = te.line_of_byte(te.focus) + 1;
            let prefix = &te.text[..te.focus];
            let line = prefix.rsplit_once('\n').map_or(prefix, |(_, tail)| tail);
            let column = line.chars().count() + 1;
            format!("Ln {row}, Col {column}")
        } else {
            let lines = line_count(&te.text);
            let line_lbl = if lines == 1 { "line" } else { "lines" };
            format!("{} · {lines} {line_lbl}", word_status(te))
        };
        let mut detail = t.number(detail, t.soft);
        if meta.format.lang().is_some() && !previewing {
            let lines = meta.gutter_lines;
            let suffix = if lines == 1 { "line" } else { "lines" };
            detail = detail.help(format!("{lines} {suffix}")).help_delay(0.45);
        }
        bar = bar
            .child(t.label(kind_label, 13., 500., t.muted).pl(4.))
            .child(el().w(6.))
            .child(t.vdivider(14.))
            .child(el().w(6.))
            .child(detail);
    }

    bar = bar.child(el().grow(1.));
    if (rich && width >= 960.)
        || (meta.format == TextFormat::Markdown && width >= 960. && !te.selected().is_empty())
    {
        bar = bar
            .child(t.number(word_status(te), t.soft))
            .child(el().w(8.));
    }
    if !rich
        && (meta.svg.is_none() || width >= 600.)
        && (meta.format != TextFormat::Markdown
            || (width >= 1040. && meta.markdown.mode != markdown::Mode::Preview))
    {
        bar = bar
            .child(
                icon_tool(t, "txt-undo", "Undo (Ctrl+Z)", &ic.undo, false, can_undo).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        with_edit(s, id, tx, TextEdit::undo);
                    },
                ),
            )
            .child(
                icon_tool(
                    t,
                    "txt-redo",
                    "Redo (Ctrl+Shift+Z)",
                    &ic.redo,
                    false,
                    can_redo,
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    with_edit(s, id, tx, TextEdit::redo);
                }),
            )
            .child(el().w(4.));
    }
    bar = bar
        .child(
            icon_tool(
                t,
                "txt-history",
                "Version history (Ctrl+Shift+H)",
                &ic.history,
                meta.history_open,
                true,
            )
            .on_press(toggle_history),
        )
        .child(
            icon_tool(
                t,
                "txt-find",
                "Find (Ctrl+F)",
                &ic.search,
                d.find_open,
                true,
            )
            .on_press(open_find),
        )
        .child(save_button(
            t,
            ic,
            meta.format,
            meta.dirty,
            previewing,
            !meta.dirty && !previewing && s.save_confirmation.is_some_and(|(doc, _)| doc == id),
        ));
    bar
}

fn history_drawer(s: &State, id: u64, meta: &TextMeta, t: &Theme, height: f32) -> El {
    let now = history::now_secs();
    let selected_id = meta.history_preview.as_ref().map(|p| p.id.as_str());
    let mut list = col()
        .key("history-list")
        .w_full()
        .grow(1.)
        .padding(8.)
        .gap(2.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(6.);

    let current_active = selected_id.is_none();
    list = list.child(
        col()
            .key("history-current")
            .role("button")
            .focusable(true)
            .no_focus_ring()
            .checked(current_active)
            .label("Current version")
            .w_full()
            .px(10.)
            .py(9.)
            .gap(2.)
            .radius(7.)
            .cursor(Cursor::Pointer)
            .fill(if current_active {
                t.active_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(if current_active { t.active_bg } else { t.hover })
            .on_press(move |s: &mut State, _tx: &mut Tx| clear_preview(s, id))
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(6.)
                    .child(t.label("Current version", 13.5, 500., t.ink))
                    .child(el().grow(1.))
                    .child(el().size(6., 6.).radius(3.).fill(if meta.dirty {
                        t.accent
                    } else {
                        t.good
                    })),
            )
            .child(t.label(
                if meta.dirty {
                    "Unsaved changes"
                } else {
                    "Matches file on disk"
                },
                12.,
                400.,
                t.soft,
            )),
    );

    if meta.versions.is_empty() {
        list = list.child(
            col()
                .w_full()
                .pt(32.)
                .px(12.)
                .gap(6.)
                .items_center()
                .child(t.label("No saved versions yet", 13.5, 500., t.muted))
                .child(
                    t.label(
                        "Save this file to start tracking its history.",
                        12.5,
                        400.,
                        t.soft,
                    )
                    .wrap(),
                ),
        );
    } else {
        list = list.child(
            t.label("Earlier versions", 11.5, 600., t.soft)
                .px(10.)
                .pt(12.)
                .pb(4.),
        );
        for (idx, v) in meta.versions.iter().enumerate() {
            let active = selected_id == Some(v.id.as_str());
            let time_label = history::format_time(v.timestamp, now);
            let words = v.words;
            let word_lbl = if words == 1 { "word" } else { "words" };
            let detail = if v.label.is_empty() {
                format!("{words} {word_lbl}")
            } else {
                format!("{words} {word_lbl} · {}", v.label)
            };
            let vid = v.id.clone();
            let tlabel = time_label.clone();
            list = list.child(
                col()
                    .key(format!("history-{idx}"))
                    .role("button")
                    .focusable(true)
                    .no_focus_ring()
                    .checked(active)
                    .label(format!("{time_label}, {detail}"))
                    .w_full()
                    .px(10.)
                    .py(8.)
                    .gap(2.)
                    .radius(7.)
                    .cursor(Cursor::Pointer)
                    .fill(if active {
                        t.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(if active { t.active_bg } else { t.hover })
                    .on_press(move |s: &mut State, _tx: &mut Tx| {
                        select_version(s, id, vid.clone(), tlabel.clone());
                    })
                    .child(t.label(time_label, 13.5, 500., t.ink))
                    .child(t.label(detail, 12., 400., t.soft)),
            );
        }
    }

    col()
        .key("version-history")
        .label("Version history")
        .size(HISTORY_W, height)
        .fill(t.stage)
        .border_sides([0., 0., 0., 1.], t.line)
        .child(
            row()
                .w_full()
                .h(TOOLBAR_H)
                .pl(14.)
                .pr(8.)
                .center_y()
                .border_sides([0., 0., 1., 0.], t.line)
                .child(t.label("Version history", 14., 600., t.ink))
                .child(el().grow(1.))
                .child(
                    t.icon_btn("history-close", "Close history (Esc)", &s.icons.x, false)
                        .size(28., 28.)
                        .no_focus_ring()
                        .on_press(close_history),
                ),
        )
        .child(list)
}

fn preview_banner(id: u64, label: &str, t: &Theme) -> El {
    row()
        .key("history-preview-bar")
        .w_full()
        .h(44.)
        .px(16.)
        .gap(10.)
        .center_y()
        .fill(t.accent_bg)
        .border_sides([0., 0., 1., 0.], t.line)
        .child(
            t.label(format!("Viewing version from {label}"), 13., 500., t.ink)
                .grow(1.)
                .truncate_middle(),
        )
        .child(
            row()
                .key("history-cancel")
                .role("button")
                .focusable(true)
                .no_focus_ring()
                .label("Cancel")
                .h(28.)
                .px(10.)
                .center()
                .radius(6.)
                .cursor(Cursor::Pointer)
                .hover(t.hover)
                .on_press(move |s: &mut State, _tx: &mut Tx| clear_preview(s, id))
                .child(t.label("Cancel", 13., 500., t.muted)),
        )
        .child(
            row()
                .key("history-restore")
                .role("button")
                .focusable(true)
                .no_focus_ring()
                .label("Restore this version")
                .h(28.)
                .px(12.)
                .center()
                .radius(6.)
                .fill(t.action_bg)
                .hover(t.action_hover)
                .cursor(Cursor::Pointer)
                .press_scale(0.97)
                .press_motion(ui::ease(0.09), ui::ease(0.16))
                .on_press(move |s: &mut State, tx: &mut Tx| restore_preview(s, id, tx))
                .child(t.label("Restore this version", 13., 600., t.action_ink)),
        )
}

pub(crate) fn reader(s: &State, d: &Doc, t: &Theme, width: f32, height: f32) -> El {
    let show_explorer = d.explorer.is_some() && d.explorer_visible(width);
    let dock_explorer = show_explorer && width >= 840.;
    let content_w = if dock_explorer {
        width - EXPLORER_W
    } else {
        width
    };
    let main = if let Some(ld) = d.large_doc.as_ref() {
        large_text::view(s, d, ld, t, content_w, height)
    } else {
        editable_reader(s, d, t, content_w, height)
    };
    if !show_explorer {
        return main;
    }
    let tree = explorer::sidebar(s, d, t, width, height);
    if dock_explorer {
        row()
            .key("code-workspace")
            .size(width, height)
            .child(tree)
            .child(main)
    } else {
        el().key("code-workspace")
            .size(width, height)
            .child(main)
            .child(
                el().key("dismiss-explorer")
                    .absolute(EXPLORER_W, 0.)
                    .size(width - EXPLORER_W, height)
                    .fill(color("#07080f36"))
                    .on_press(move |s: &mut State, tx: &mut Tx| explorer::toggle(s, width, tx)),
            )
            .child(
                ui::floating(tree)
                    .absolute(0., 0.)
                    .shadow(8., 28., color("#00000048")),
            )
    }
}

fn match_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let (folded, offsets) = pdf::fold_with_orig_offsets(text);
    folded
        .match_indices(query)
        .map(|(start, m)| {
            let last = offsets[start + m.len() - 1];
            offsets[start]..last + text[last..].chars().next().unwrap().len_utf8()
        })
        .collect()
}
fn main_scroll_key(id: u64, meta: &TextMeta) -> String {
    if meta.history_preview.is_some() {
        format!("version-scroll-{id}")
    } else if meta.markdown.mode == markdown::Mode::Preview {
        format!("md-view-{id}")
    } else {
        format!("text-scroll-{id}")
    }
}

// The source and rendered Markdown can have very different line counts.
// Give each its own offset and never overwrite either from a history preview.
fn remember_scroll(view: El, key: String, id: u64, meta: &TextMeta, preview: bool) -> El {
    let pane = usize::from(preview);
    let [x, y] = meta.positions[pane];
    let view = view.key(key.clone());
    if meta.history_preview.is_some() {
        return view;
    }
    view.on_mount(move |_: &mut State, tx: &mut Tx| {
        if x > 0. || y > 0. {
            tx.scroll_to_instant(&key, x, y);
        }
        tx.live_only();
    })
    .on_scroll_offset_state(move |s: &mut State, pos: rune::ScrollPos, tx| {
        if let Some(d) = s.doc_mut().filter(|d| d.id == id)
            && let Some(meta) = &mut d.text_meta
            && meta.history_preview.is_none()
        {
            meta.positions[pane] = pos.offset.map(|v| v.max(0.));
        }
        tx.live_only();
    })
}

// Start on the occurrence the reader selected, even far down the file.
pub(super) fn find_selection(d: &mut Doc) {
    let (Some(meta), Some(live)) = (&mut d.text_meta, &d.body) else {
        return;
    };
    let edit = if let Some(version) = &meta.history_preview {
        &version.edit
    } else if meta.markdown.mode == markdown::Mode::Preview {
        meta.markdown.rendered.as_ref().unwrap_or(live)
    } else {
        live
    };
    let selection = edit.selected();
    if selection.is_empty() || selection.len() > 1024 || selection.contains(['\r', '\n']) {
        return;
    }
    let query = selection.trim();
    if query.is_empty() || query.chars().count() > 256 {
        return;
    }
    let start = edit.range().0 + (selection.len() - selection.trim_start().len());
    d.find_input = TextEdit::new(query);
    let hits = match_ranges(&edit.text, &query.to_lowercase());
    meta.match_idx = hits.iter().position(|hit| hit.start == start).unwrap_or(0);
    meta.matches = hits.into();
}

fn search_changed(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    let Some(meta) = d.text_meta.as_mut() else {
        return;
    };
    meta.matches.take();
    meta.match_idx = 0;
    if !d.find_input.text.trim().is_empty() {
        tx.scroll_center_highlight_unless_visible_in_instant(
            main_scroll_key(d.id, meta),
            format!("doc-sheet-{}", d.id),
            "text-hit",
        );
    }
}
pub(super) fn jump_match(s: &mut State, delta: isize, tx: &mut Tx) {
    let Some(d) = s.doc_mut() else { return };
    let Some(meta) = d.text_meta.as_mut() else {
        return;
    };
    let total = meta.matches.get().map_or(0, Vec::len);
    if total == 0 {
        return;
    }
    meta.match_idx =
        (meta.match_idx.min(total - 1) as isize + delta).rem_euclid(total as isize) as usize;
    tx.scroll_center_highlight_in(
        main_scroll_key(d.id, meta),
        format!("doc-sheet-{}", d.id),
        "text-hit",
    );
    tx.focus("find-input", false);
}

fn sheet_inset(pane: f32, split: bool) -> f32 {
    let padding = if split || pane < 720. { 24. } else { 32. };
    ((pane - 780.) * 0.5).max(0.).floor() + padding
}

fn svg_canvas_dims(body_w: f32, avail_h: f32, stacked: bool) -> (f32, f32) {
    if stacked {
        let canvas_h = (avail_h * 0.45).round().max(140.);
        (body_w, canvas_h)
    } else {
        let half = (body_w / 2.).floor();
        (body_w - half, avail_h.max(120.))
    }
}

fn editable_reader(s: &State, d: &Doc, t: &Theme, width: f32, height: f32) -> El {
    let ic = &s.icons;
    let Some(live_te) = d.body.as_ref() else {
        return col().grow(1.0).w_full().center().child(t.label(
            d.error.as_deref().unwrap_or("Loading document…"),
            14.0,
            450.0,
            if d.error.is_some() { t.bad } else { t.soft },
        ));
    };
    let Some(meta) = d.text_meta.as_ref() else {
        return el();
    };
    let id = d.id;
    let code_lang = meta.format.lang();
    let previewing = meta.history_preview.is_some();
    let md = meta.format == TextFormat::Markdown && !previewing;
    let split =
        md && meta.markdown.mode == markdown::Mode::Split && width >= 960. && !meta.history_open;
    let visual = md && meta.markdown.mode == markdown::Mode::Write;
    let rendered = md && meta.markdown.mode == markdown::Mode::Preview;
    let active_te = if rendered {
        meta.markdown.rendered.as_ref().unwrap_or(live_te)
    } else {
        meta.history_preview.as_ref().map_or(live_te, |p| &p.edit)
    };

    let mut highlights = Vec::new();
    if md && !rendered && !visual {
        highlights.extend(meta.markdown.highlights(t));
    }
    if let Some(lang) = code_lang {
        if previewing {
            if active_te.text.len() <= MAX_HIGHLIGHT_BYTES {
                for tok in syntax::highlight(&active_te.text, lang) {
                    highlights.push(
                        rune::TextHighlight::new(tok.start..tok.end, Color::TRANSPARENT)
                            .color(syntax::token_color(tok.kind, t))
                            .pad(0.)
                            .radius(0.)
                            .vpad(0.),
                    );
                }
            }
        } else {
            highlights.reserve(meta.tokens.len());
            for tok in &meta.tokens {
                if tok.start < tok.end && tok.end <= active_te.text.len() {
                    highlights.push(
                        rune::TextHighlight::new(tok.start..tok.end, Color::TRANSPARENT)
                            .color(syntax::token_color(tok.kind, t))
                            .pad(0.)
                            .radius(0.)
                            .vpad(0.),
                    );
                }
            }
        }
    }

    let search = if d.find_open {
        let query = d.find_input.text.trim().to_lowercase();
        let hits = meta
            .matches
            .get_or_init(|| match_ranges(&active_te.text, &query));
        let total = hits.len();
        let idx = meta.match_idx.min(total.saturating_sub(1));
        let status = if query.is_empty() {
            String::new()
        } else if total == 0 {
            "No matches".into()
        } else {
            format!("{} / {total}", idx + 1)
        };
        for (i, r) in hits
            .iter()
            .enumerate()
            .skip(idx.saturating_sub(250))
            .take(500)
        {
            if i == idx {
                highlights
                    .push(rune::TextHighlight::new(r.clone(), color("#6b93ff99")).key("text-hit"));
            } else {
                highlights.push(rune::TextHighlight::new(r.clone(), color("#6b93ff40")));
            }
        }
        Some((status, total > 0))
    } else {
        None
    };

    let dock_history = meta.history_open && width >= 900.;
    let body_w = if dock_history {
        width - HISTORY_W
    } else {
        width
    };

    let mut top_chrome = TOOLBAR_H;
    let mut main_col = col().size(body_w, height).fill(t.paper_bg()).child(
        if let Some((status, has_hits)) = search {
            find_bar(
                d,
                t,
                ic,
                body_w,
                status,
                has_hits,
                search_changed,
                jump_match,
            )
        } else if let Some(input) = &d.goto_input {
            goto_bar(input, t, ic, body_w, line_count(&active_te.text))
        } else {
            toolbar(
                s,
                d,
                active_te,
                meta,
                t,
                body_w,
                (height - TOOLBAR_H).max(120.),
            )
        },
    );

    if let Some(preview) = &meta.history_preview {
        top_chrome += 44.;
        main_col = main_col.child(preview_banner(id, &preview.label, t));
    }

    let svg_split = meta.svg.is_some();
    let svg_stacked = svg_split && body_w < 640.;
    let avail_h = (height - top_chrome).max(120.);
    let (code_pane_w, code_pane_h) = if svg_split && svg_stacked {
        let (_, ch) = svg_canvas_dims(body_w, avail_h, true);
        (body_w, (avail_h - ch).max(120.))
    } else if svg_split {
        ((body_w / 2.).floor(), avail_h)
    } else {
        (body_w, avail_h)
    };

    let scale = s.font_scale;
    let body_style = if meta.format.is_rich() || rendered || visual {
        ui::sans(16.5 * scale, 400.).lh(27. * scale)
    } else if code_lang.is_some() {
        rune::TextStyle::new(13.5 * scale, 400.)
            .family(rune::Family::Named("IBM Plex Mono"))
            .lh(CODE_LINE_H * scale)
    } else {
        rune::TextStyle::new(14.5 * scale, 400.)
            .family(rune::Family::Named("IBM Plex Mono"))
            .lh(24. * scale)
    };
    let mut editor = text_input(active_te, body_style)
        .key(if previewing {
            format!("doc-preview-{id}")
        } else {
            format!("doc-body-{id}")
        })
        .label(if rendered {
            "Markdown preview"
        } else if previewing {
            "Version preview"
        } else {
            "Document editor"
        })
        .placeholder("Start typing…", t.soft)
        .color(t.ink)
        .caret(
            t.accent,
            color(if t.light { "#2452ff28" } else { "#6b93ff40" }),
        )
        .no_focus_ring()
        .min_h(code_pane_h)
        .text_highlights(highlights);
    if code_lang.is_none() {
        editor = editor.w_full();
    }
    if let Some(lang) = code_lang {
        if !previewing {
            editor = editor.on_input_key(move |s: &mut State, ev, _tx| {
                if !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt {
                    if ev.key == Key::Tab {
                        if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
                            && let Some(te) = d.body.as_mut()
                        {
                            indent_lines(te, lang.indent(), ev.mods.shift);
                            if let Some(meta) = d.text_meta.as_mut() {
                                meta.dirty = true;
                                meta.refresh_code(&te.text);
                            }
                        }
                        return true;
                    }
                    if ev.key == Key::Enter && !ev.mods.shift {
                        if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
                            && let Some(te) = d.body.as_mut()
                        {
                            auto_indent_enter(te, lang.indent());
                            if let Some(meta) = d.text_meta.as_mut() {
                                meta.dirty = true;
                                meta.refresh_code(&te.text);
                            }
                        }
                        return true;
                    }
                }
                false
            });
        }
    }
    if rendered {
        editor = editor.read_only(true).on_edit_opt(|s: &mut State| {
            s.doc_mut()?.text_meta.as_mut()?.markdown.rendered.as_mut()
        });
    } else if previewing {
        editor = editor.read_only(true).on_edit_opt(|s: &mut State| {
            s.doc_mut()
                .and_then(|d| d.text_meta.as_mut())
                .and_then(|m| m.history_preview.as_mut())
                .map(|p| &mut p.edit)
        });
    } else {
        editor = editor
            .on_edit_opt(|s: &mut State| s.doc_mut().and_then(|d| d.body.as_mut()))
            .on_input_change(move |s: &mut State, _tx| mark_dirty(s, id));
    }
    if meta.format.is_rich() || rendered {
        editor = editor.rich_style(rich_style(t)).code_spacing(8.);
    } else if md {
        if visual {
            editor = meta.markdown.decorate(editor, active_te, t, scale);
        }
        editor = markdown::editor_keys(editor, id);
    }

    let mut scroll = remember_scroll(col(), main_scroll_key(id, meta), id, meta, rendered)
        .w_full()
        .grow(1.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(24.);
    if let Some(_lang) = code_lang {
        // Code always soft-wraps to the available pane width.
        let code_row = row()
            .w(code_pane_w)
            .key(format!("doc-sheet-{id}"))
            .child(
                editor
                    .w(code_pane_w)
                    .pl(18.)
                    .pr(20.)
                    .pt(18.)
                    .pb(120.),
            );
        scroll = scroll.child(code_row);
    } else {
        // The margins belong to the input. Rune hit-tests its padding against
        // the nearest line, including wrapped lines and drags across the pane.
        let pane = if split { (body_w / 2.).floor() } else { body_w };
        let inset = sheet_inset(pane, split);
        let top = if split || height < 540. { 24. } else { 36. };
        scroll = scroll.child(
            col()
                .key(format!("doc-sheet-{id}"))
                .w_full()
                .child(editor.px(inset).pt(top).pb(120.)),
        );
    }
    if let Some(svg) = &meta.svg {
        let (canvas_w, canvas_h) = svg_canvas_dims(body_w, avail_h, svg_stacked);
        let mut preview_pane = crate::svg_preview::preview_surface(
            format!("svg-preview-split-{id}"),
            svg.px.as_ref(),
            svg.backdrop,
            t,
            canvas_w,
            canvas_h,
            svg.zoom,
            svg.pan,
            28.,
        )
        .border_sides(
            if svg_stacked {
                [0., 0., 1., 0.]
            } else {
                [0., 0., 0., 1.]
            },
            t.edge,
        );
        if let Some((_, rw, rh)) = svg.px.as_ref() {
            let vp = crate::svg_preview::SvgViewport {
                w: canvas_w,
                h: canvas_h,
                rw: *rw,
                rh: *rh,
                pad: 28.,
            };
            preview_pane = preview_pane
                .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
                    if drag.phase == rune::Phase::Up || drag.cancelled() {
                        tx.set_cursor(None);
                    }
                    let Some(d) = s.docs.iter_mut().find(|d| d.id == id) else {
                        return;
                    };
                    let (Some(te), Some(svg)) = (
                        d.body.as_ref(),
                        d.text_meta.as_mut().and_then(|m| m.svg.as_mut()),
                    ) else {
                        return;
                    };
                    if drag.phase == rune::Phase::Down {
                        if drag.clicks == 2 {
                            vp.inspect_at(&mut svg.zoom, &mut svg.pan, drag.x, drag.y);
                            svg.ensure_resolution(&te.text);
                        }
                        drag.data_xy = svg.pan;
                        drag.data_rect = [0., 0., 0., 0.];
                        if vp.can_pan(svg.zoom) {
                            tx.set_cursor(Some(Cursor::Grabbing));
                        }
                    } else if drag.cancelled() {
                        svg.pan = drag.data_xy;
                    } else {
                        let [prev_dx, prev_dy, ..] = drag.data_rect;
                        let speed = if drag.press_mods().shift { 0.25 } else { 1. };
                        vp.pan_by(
                            svg.zoom,
                            &mut svg.pan,
                            (drag.dx - prev_dx) * speed,
                            (drag.dy - prev_dy) * speed,
                        );
                        drag.data_rect = [drag.dx, drag.dy, 0., 0.];
                    }
                    tx.instant();
                })
                .on_smart_magnify(move |s: &mut State, x, y, tx| {
                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
                        && let (Some(te), Some(svg)) = (
                            d.body.as_ref(),
                            d.text_meta.as_mut().and_then(|m| m.svg.as_mut()),
                        )
                    {
                        vp.inspect_at(&mut svg.zoom, &mut svg.pan, x, y);
                        svg.ensure_resolution(&te.text);
                    }
                    tx.instant();
                    true
                })
                .on_wheel(move |s: &mut State, e: rune::WheelEvent, tx| {
                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
                        && let (Some(te), Some(svg)) = (
                            d.body.as_ref(),
                            d.text_meta.as_mut().and_then(|m| m.svg.as_mut()),
                        )
                    {
                        if (e.precise || e.touch) && !e.notch && !e.mods.cmd && !e.mods.ctrl {
                            vp.pan_by(svg.zoom, &mut svg.pan, e.dx, e.dy);
                        } else {
                            let delta = e.ticks.map_or(e.dy / 220., |ticks| ticks * 1.25_f32.ln());
                            let factor = delta.clamp(-0.7, 0.7).exp();
                            let target = svg.zoom * factor;
                            vp.zoom_at(&mut svg.zoom, &mut svg.pan, target, e.x, e.y);
                            svg.ensure_resolution(&te.text);
                        }
                    }
                    tx.instant();
                    true
                })
                .on_magnify(move |s: &mut State, e: rune::MagnifyEvent, tx| {
                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == id)
                        && let (Some(te), Some(svg)) = (
                            d.body.as_ref(),
                            d.text_meta.as_mut().and_then(|m| m.svg.as_mut()),
                        )
                    {
                        let target = svg.zoom * (1. + e.delta);
                        vp.zoom_at(&mut svg.zoom, &mut svg.pan, target, e.x, e.y);
                        svg.ensure_resolution(&te.text);
                    }
                    tx.instant();
                    true
                });
        }
        if let Some(err) = &svg.error {
            preview_pane = preview_pane.child(
                row()
                    .key(format!("svg-split-err-{id}"))
                    .absolute(12., 12.)
                    .px(10.)
                    .py(6.)
                    .radius(7.)
                    .fill(t.stage)
                    .border(1., t.bad)
                    .child(
                        t.label(format!("SVG error: {err}"), 12., 500., t.bad)
                            .max_w((canvas_w - 48.).max(100.))
                            .truncate_middle(),
                    ),
            );
        }
        if svg_stacked {
            main_col = main_col.child(
                col()
                    .w_full()
                    .grow(1.)
                    .child(preview_pane)
                    .child(col().w(code_pane_w).h(code_pane_h).child(scroll)),
            );
        } else {
            main_col = main_col.child(
                row()
                    .w_full()
                    .grow(1.)
                    .child(col().w(code_pane_w).h_full().child(scroll))
                    .child(preview_pane),
            );
        }
    } else if split && let Some(preview) = &meta.markdown.rendered {
        let half = (body_w / 2.).floor();
        let preview = text_input(preview, ui::sans(16. * scale, 400.).lh(26. * scale))
            .key(format!("md-render-{id}"))
            .label("Markdown preview")
            .read_only(true)
            .no_focus_ring()
            .w_full()
            .color(t.ink)
            .rich_style(rich_style(t))
            .code_spacing(8.)
            .on_edit_opt(|s: &mut State| {
                s.doc_mut()?.text_meta.as_mut()?.markdown.rendered.as_mut()
            });
        main_col = main_col.child(
            row()
                .w_full()
                .grow(1.)
                .child(col().w(half).h_full().child(scroll))
                .child(
                    remember_scroll(col(), format!("md-view-{id}"), id, meta, true)
                        .w(body_w - half)
                        .h_full()
                        .fill(t.paper_bg())
                        .border_sides([0., 0., 0., 1.], t.edge)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            preview
                                .px(sheet_inset(body_w - half, true))
                                .pt(24.)
                                .pb(120.)
                                .min_h((height - top_chrome).max(120.)),
                        ),
                ),
        );
    } else {
        main_col = main_col.child(scroll);
    }

    let pane_for_slash = if split { (body_w / 2.).floor() } else { body_w };
    let slash_inset = sheet_inset(pane_for_slash, split);
    if md && !rendered {
        main_col = main_col.on_layout_tx(move |s: &mut State, [x, y, _, _], tx| {
            if let Some(d) = s.doc_mut().filter(|d| d.id == id)
                && let Some(meta) = &mut d.text_meta
                && meta.format == TextFormat::Markdown
            {
                meta.markdown.slash.set_origin(x, y);
            }
            tx.live_only();
        });
        if let Some(menu) = meta
            .markdown
            .slash_menu(s, id, live_te, t, body_w, height, slash_inset)
        {
            main_col = main_col.child(menu);
        }
    }

    if !meta.history_open {
        return main_col.key("text-reader");
    }
    let drawer = history_drawer(s, id, meta, t, height);
    if dock_history {
        row()
            .key("text-reader")
            .size(width, height)
            .child(main_col)
            .child(drawer)
    } else {
        el().key("text-reader")
            .size(width, height)
            .child(main_col)
            .child(ui::floating(drawer).absolute(width - HISTORY_W, 0.).shadow(
                -8.,
                28.,
                color("#00000048"),
            ))
    }
}

fn auto_indent_enter(te: &mut TextEdit, indent_unit: &str) {
    let (a, _b) = te.range();
    let line_start = te.text[..a].rfind('\n').map_or(0, |n| n + 1);
    let before = &te.text[line_start..a];
    let lead_len = before
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    let mut indent = before[..lead_len].to_owned();
    if before.trim_end().ends_with(['{', ':']) {
        indent.push_str(indent_unit);
    }
    te.insert(&format!("\n{indent}"));
}

fn indent_lines(te: &mut TextEdit, indent_unit: &str, dedent: bool) {
    let (a, b) = te.range();
    if !dedent && a == b {
        te.paste(indent_unit);
        return;
    }
    indent_block(te, indent_unit, dedent);
}

fn indent_block(te: &mut TextEdit, indent_unit: &str, dedent: bool) {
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
    let mut out = String::with_capacity(block.len() + if dedent { 0 } else { 16 });
    let mut first_delta: isize = 0;
    let mut total_delta: isize = 0;
    for (i, line) in block.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if dedent {
            let remove = if let Some(rest) = line.strip_prefix(indent_unit) {
                line.len() - rest.len()
            } else if line.starts_with('\t') {
                1
            } else {
                line.bytes()
                    .take(indent_unit.len())
                    .take_while(|&c| c == b' ')
                    .count()
            };
            out.push_str(&line[remove..]);
            let d = -(remove as isize);
            if i == 0 {
                first_delta = d;
            }
            total_delta += d;
        } else if !line.is_empty() {
            out.push_str(indent_unit);
            out.push_str(line);
            let d = indent_unit.len() as isize;
            if i == 0 {
                first_delta = d;
            }
            total_delta += d;
        }
    }
    te.set_selection(start, end);
    te.insert(&out);
    if a == b {
        let next = (a as isize + first_delta).max(start as isize) as usize;
        te.set_caret(next.min(te.text.len()));
    } else {
        let next_a = (a as isize + first_delta).max(start as isize) as usize;
        let next_b = (b as isize + total_delta).max(next_a as isize) as usize;
        te.set_selection(next_a.min(te.text.len()), next_b.min(te.text.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{KeyEvent, Mods};

    fn markdown_doc(source: &str) -> Doc {
        let loaded = writing::LoadedText {
            format: TextFormat::Markdown,
            content: source.to_owned(),
            crlf: false,
            html_shell: None,
        };
        let mut doc = State::make_doc(1, None, "notes".into(), Kind::Text);
        doc.body = Some(build_edit(&loaded));
        doc.text_meta = Some(TextMeta::from_loaded(&loaded));
        doc
    }

    #[test]
    fn text_zoom_clamps_and_resets_without_editing() {
        let mut s = State::empty();
        let mut tx = Tx::default();
        s.docs.push(markdown_doc("word"));
        s.active = Some(0);
        for _ in 0..15 {
            zoom(&mut s, '=', &mut tx);
        }
        assert_eq!(s.font_scale, 2.);
        for _ in 0..15 {
            zoom(&mut s, '-', &mut tx);
        }
        assert_eq!(s.font_scale, 0.7);
        zoom(&mut s, '0', &mut tx);
        assert_eq!(s.font_scale, 1.);
        assert!(s.feedback.is_none());
        assert_eq!(s.docs[0].body.as_ref().unwrap().text, "word");
        assert!(!s.docs[0].text_meta.as_ref().unwrap().dirty);
    }

    #[test]
    fn word_count_tracks_selection_without_changing_text() {
        let mut edit = TextEdit::new("one two three");
        assert_eq!(word_status(&edit), "3 words");
        edit.set_selection(7, 0);
        assert_eq!(word_status(&edit), "2 / 3 words");
    }

    #[test]
    fn find_follows_selected_occurrence_and_ignores_multiline_selections() {
        let mut d = markdown_doc("Café\n  café  ");
        d.body.as_mut().unwrap().set_selection(13, 6);
        find_selection(&mut d);
        assert_eq!(d.find_input.text, "café");
        assert_eq!(d.text_meta.as_ref().unwrap().match_idx, 1);
        d.body.as_mut().unwrap().set_selection(0, 13);
        find_selection(&mut d);
        assert_eq!(d.find_input.text, "café");
    }

    #[test]
    fn reopen_markdown_preserves_panes_and_caret_without_selecting_or_storing_text() {
        let text = "# Notes\n\nConfidential";
        for mode in [
            markdown::Mode::Write,
            markdown::Mode::Source,
            markdown::Mode::Preview,
            markdown::Mode::Split,
        ] {
            let mut doc = markdown_doc(text);
            let body = doc.body.as_mut().unwrap();
            assert_eq!(body.focus, 0);
            body.set_selection(2, 7);
            let meta = doc.text_meta.as_mut().unwrap();
            meta.markdown.mode = mode;
            meta.positions = [[0., 476.], [0., 210.]];
            let json = serde_json::to_string(&Preferences::capture(&doc)).unwrap();
            assert!(!json.contains("Confidential"));
            let mut next = markdown_doc(text);
            serde_json::from_str::<Preferences>(&json)
                .unwrap()
                .apply(&mut next);
            let meta = next.text_meta.unwrap();
            assert!(!meta.dirty);
            assert_eq!(meta.markdown.mode, mode);
            assert_eq!(meta.markdown.rendered.is_some(), mode.needs_preview());
            assert_eq!(meta.positions, [[0., 476.], [0., 210.]]);
            let edit = next.body.unwrap();
            assert_eq!((edit.anchor, edit.focus), (7, 7));
            assert_eq!(edit.text.as_str(), text);
        }
    }

    #[test]
    fn reopening_after_an_external_edit_clamps_the_caret_to_utf8_boundaries() {
        let mut next = markdown_doc("a🌊");
        for (caret, expected) in [(2, 1), (usize::MAX, 5)] {
            Preferences {
                caret,
                ..Default::default()
            }
            .apply(&mut next);
            assert_eq!(next.body.as_ref().unwrap().focus, expected);
        }
    }

    #[test]
    fn collapsed_file_tree_stays_collapsed_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut old = State::make_doc(1, None, "project".into(), Kind::Text);
        old.explorer_open = Some(false);
        let mut next = State::make_doc(2, None, "project".into(), Kind::Text);
        next.explorer = explorer::Explorer::from_root(dir.path().to_owned(), None);
        assert!(next.explorer_visible(1200.));
        Preferences::capture(&old).apply(&mut next);
        assert!(!next.explorer_visible(1200.));
    }

    #[test]
    fn plain_and_markdown_editors_type_newline_paste_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let txt_path = dir.path().join("note.txt");
        fs::write(&txt_path, "first").unwrap();
        let mut s = State::new();
        s.open_external(std::slice::from_ref(&txt_path));
        let loaded = writing::read_text(&txt_path, "txt").unwrap();
        let id = s.doc().unwrap().id;
        {
            let d = s.doc_mut().unwrap();
            d.loading = false;
            d.body = Some(build_edit(&loaded));
            d.text_meta = Some(TextMeta::from_loaded(&loaded));
            let te = d.body.as_mut().unwrap();
            te.set_selection(te.text.len(), te.text.len());
            te.key(
                &KeyEvent {
                    key: Key::Enter,
                    mods: Mods::default(),
                },
                None,
            );
            te.paste("second line");
            assert_eq!(te.text, "first\nsecond line");
            assert!(te.is_plain());
        }
        mark_dirty(&mut s, id);
        save(&mut s, false, &mut Tx::default());
        assert_eq!(fs::read_to_string(&txt_path).unwrap(), "first\nsecond line");
        assert!(!s.doc().unwrap().text_meta.as_ref().unwrap().dirty);

        let (saved_id, deadline) = s.save_confirmation.unwrap();
        assert_eq!(saved_id, id);
        let mut tx = Tx::default();
        assert!(crate::poll(&mut s, deadline, &mut tx));
        assert!(s.save_confirmation.is_none());
        save(&mut s, false, &mut tx);
        s.doc_mut().unwrap().body.as_mut().unwrap().paste("!");
        mark_dirty(&mut s, id);
        assert!(s.save_confirmation.is_none());
        save_with_feedback(
            &mut s,
            id,
            dir.path().join("missing/note.txt"),
            true,
            &mut tx,
        );
        assert!(s.message.contains("Could not save"));
        assert!(s.save_confirmation.is_none());
        assert!(s.doc().unwrap().dirty());

        // Markdown edits keep the actual source including line boundaries.
        let md_path = dir.path().join("doc.md");
        fs::write(&md_path, "# Hello\n\nWorld").unwrap();
        let loaded = writing::read_text(&md_path, "md").unwrap();
        let mut te = build_edit(&loaded);
        assert!(te.is_plain());
        let end = te.text.len();
        te.set_selection(end, end);
        te.key(
            &KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            },
            None,
        );
        te.paste("**bold text**");
        let md =
            writing::serialize_for_save(TextFormat::Markdown, &te.text, &te.to_html(), false, None);
        assert_eq!(md, "# Hello\n\nWorld\n**bold text**");
    }

    #[test]
    fn code_auto_indent_and_multiline_indent_dedent() {
        let mut te = TextEdit::new("fn main() {");
        te.set_caret(te.text.len());
        auto_indent_enter(&mut te, "    ");
        assert_eq!(te.text, "fn main() {\n    ");

        let mut te = TextEdit::new("alpha\n\nbeta");
        te.set_selection(0, te.text.len());
        indent_lines(&mut te, "  ", false);
        assert_eq!(te.text, "  alpha\n\n  beta");
        indent_lines(&mut te, "  ", true);
        assert_eq!(te.text, "alpha\n\nbeta");

        let mut te = TextEdit::new("   x");
        te.set_caret(4);
        indent_lines(&mut te, "  ", true);
        assert_eq!(te.text, " x");
        assert_eq!(te.focus, 2);
    }

    #[test]
    fn save_refuses_to_overwrite_external_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "original").unwrap();
        let mut s = State::new();
        s.open_external(std::slice::from_ref(&path));
        let loaded = writing::read_text(&path, "txt").unwrap();
        let id = s.doc().unwrap().id;
        {
            let d = s.doc_mut().unwrap();
            d.loading = false;
            d.body = Some(build_edit(&loaded));
            d.text_meta = Some(TextMeta::from_loaded(&loaded));
            d.body.as_mut().unwrap().paste("local ");
        }
        mark_dirty(&mut s, id);
        fs::write(&path, "external change").unwrap();
        let err = save_to_path(&mut s, id, path.clone(), false).unwrap_err();
        assert!(err.contains("changed on disk"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "external change");
    }

    #[test]
    fn save_refuses_to_overwrite_external_html_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.html");
        fs::write(&path, "<p>original</p>").unwrap();
        let mut s = State::new();
        s.open_external(std::slice::from_ref(&path));
        let loaded = writing::read_text(&path, "html").unwrap();
        let id = s.doc().unwrap().id;
        {
            let d = s.doc_mut().unwrap();
            d.loading = false;
            d.body = Some(build_edit(&loaded));
            d.text_meta = Some(TextMeta::from_loaded(&loaded));
            d.body.as_mut().unwrap().paste("local ");
        }
        mark_dirty(&mut s, id);
        fs::write(&path, "<p>external change</p>").unwrap();
        let err = save_to_path(&mut s, id, path.clone(), false).unwrap_err();
        assert!(err.contains("changed on disk"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "<p>external change</p>");
    }
}
