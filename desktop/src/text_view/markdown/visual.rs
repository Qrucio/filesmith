// The authored bytes stay in Rune's plain TextEdit. Display transforms map
// pointer hits, selections, caret motion and IME input back to those bytes.
use super::*;
use std::ops::Range;

#[derive(Clone, Debug, Default)]
pub(super) struct Visual {
    hidden: Vec<Range<usize>>,
    block_prefixes: Vec<Range<usize>>,
    replacements: Vec<(Range<usize>, &'static str)>,
    inline: Vec<Inline>,
    links: Vec<(Range<usize>, String)>,
    quotes: Vec<Range<usize>>,
    quote_depth: usize,
    code_blocks: Vec<CodeBlock>,
    task_stack: Vec<Option<usize>>,
    task_markers: Vec<(Range<usize>, bool)>,
    done_tasks: Vec<Range<usize>>,
    markers: Vec<Range<usize>>,
}

#[derive(Clone, Debug)]
struct Inline {
    outer: Range<usize>,
    body: Range<usize>,
    kind: Kind,
}

#[derive(Clone, Debug)]
struct CodeBlock {
    body: Range<usize>,
    tokens: Vec<Token>,
}

const RULE_TEXT: &str = "────────────────────────────";

fn trim_trailing_newlines(source: &str, range: Range<usize>) -> Range<usize> {
    let end = source[range.clone()].trim_end_matches(['\r', '\n']).len();
    range.start..range.start + end
}

/// Find the matching unescaped `]` for a `[` at byte 0, skipping backtick spans.
fn find_label_end(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut i = 1;
    let mut depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'`' => {
                let ticks = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                let mut j = i + ticks;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let run = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                        j += run;
                        if run == ticks {
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
                i = j;
            }
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn resolve_fence_lang(info: &str) -> Option<Lang> {
    let token = info.split_whitespace().next()?.to_ascii_lowercase();
    let ext = match token.as_str() {
        "rust" => "rs",
        "python" | "py3" => "py",
        "javascript" => "js",
        "typescript" => "ts",
        "shell" | "console" | "zsh" | "bash" => "sh",
        "csharp" | "c#" => "cs",
        "ruby" => "rb",
        "golang" => "go",
        "kotlin" => "kt",
        "c++" => "cpp",
        "html" | "htm" => "xml",
        other => other,
    };
    Lang::from_ext(ext)
}

fn current_line(text: &str, pos: usize) -> &str {
    let pos = text.floor_char_boundary(pos.min(text.len()));
    let start = text[..pos].rfind('\n').map_or(0, |n| n + 1);
    let end = text[pos..].find('\n').map_or(text.len(), |n| pos + n);
    &text[start..end]
}

pub(super) fn is_ordered_marker(trimmed: &str) -> Option<usize> {
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &trimmed[digits..];
    if (rest.starts_with(". ") || rest.starts_with(") ")) && rest.len() >= 2 {
        Some(digits + 2)
    } else {
        None
    }
}

fn allowed_link_url(raw: &str) -> Option<String> {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:"))
        .then(|| url.to_owned())
}

impl Visual {
    fn paired(&mut self, outer: Range<usize>, n: usize, kind: Kind) {
        if outer.len() <= 2 * n {
            return;
        }
        let body = outer.start + n..outer.end - n;
        self.hidden.push(outer.start..body.start);
        self.hidden.push(body.end..outer.end);
        self.inline.push(Inline { outer, body, kind });
    }

    fn hide_block_prefix(&mut self, range: Range<usize>) {
        if range.start < range.end {
            self.hidden.push(range.clone());
            self.block_prefixes.push(range);
        }
    }

    /// Move a collapsed caret that starts immediately before a concealed block
    /// prefix (such as `# `, `> `, `- [ ] `, or an opening code fence) into the
    /// visible content so typing right after opening never breaks the block.
    pub(super) fn snap_caret(&self, te: &mut TextEdit) {
        if te.anchor != te.focus {
            return;
        }
        let mut pos = te.focus;
        loop {
            let next = self
                .block_prefixes
                .iter()
                .filter(|r| pos >= r.start && pos < r.end)
                .map(|r| r.end)
                .max();
            match next {
                Some(end) if end > pos => pos = end,
                _ => break,
            }
        }
        if pos != te.focus {
            te.set_caret(pos);
        }
    }

    pub(super) fn link_url_at(&self, byte: usize) -> Option<String> {
        self.links
            .iter()
            .rev()
            .find(|(r, _)| byte >= r.start && byte < r.end)
            .map(|(_, url)| url.clone())
    }

    pub(super) fn toggle_task_at(&self, te: &mut TextEdit, byte: usize) -> bool {
        let Some((range, done)) = self.task_markers.iter().find(|(r, _)| r.contains(&byte)) else {
            return false;
        };
        if range.end > te.text.len() {
            return false;
        }
        let (old_a, old_b) = te.range();
        let replacement = if *done { "[ ]" } else { "[x]" };
        te.set_selection(range.start, range.end);
        te.insert(replacement);
        te.set_selection(old_a, old_b);
        true
    }

    // Use parser ranges rather than matching punctuation globally. Escaped
    // delimiters, code contents, and incomplete Markdown stay literal.
    pub(super) fn parse(
        &mut self,
        source: &str,
        event: &Event<'_>,
        r: Range<usize>,
    ) -> Option<Kind> {
        let raw = &source[r.clone()];
        let start = r.start;
        let kind = match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let title = raw.trim_start_matches(' ');
                let hashes = title.bytes().take_while(|b| *b == b'#').count();
                if hashes > 0 && title[hashes..].starts_with([' ', '\t']) {
                    let ws = title[hashes..]
                        .bytes()
                        .take_while(|b| matches!(b, b' ' | b'\t'))
                        .count();
                    self.hide_block_prefix(start..start + raw.len() - title.len() + hashes + ws);
                } else if hashes == 0
                    && let Some((body, underline)) = raw.trim_end().rsplit_once('\n')
                    && !underline.trim().is_empty()
                    && underline.trim().chars().all(|c| matches!(c, '-' | '='))
                {
                    self.hidden
                        .push(start + body.len()..start + raw.trim_end().len());
                }
                Kind::Heading(*level as u8)
            }
            Event::Start(Tag::Strong) => Kind::Bold,
            Event::Start(Tag::Emphasis) => Kind::Italic,
            Event::Start(Tag::Strikethrough) => Kind::Strike,
            Event::Code(_) => Kind::InlineCode,
            Event::Start(Tag::CodeBlock(block)) => {
                let mut body = trim_trailing_newlines(source, r.clone());
                let mut lang = None;
                if let pulldown_cmark::CodeBlockKind::Fenced(info) = block {
                    lang = resolve_fence_lang(info);
                    let trimmed_open = raw.trim_start_matches(' ');
                    let fence_byte = trimmed_open.as_bytes().first().copied();
                    let open_len = fence_byte
                        .filter(|b| matches!(b, b'`' | b'~'))
                        .map_or(0, |fc| {
                            trimmed_open.bytes().take_while(|&b| b == fc).count()
                        });
                    if let Some((_, content)) = raw.split_once('\n') {
                        let offset = r.end - content.len();
                        self.hide_block_prefix(start..offset);
                        let end = raw.trim_end();
                        let last_raw = end.rsplit('\n').next().unwrap_or("");
                        let closing_line_start = start + end.len() - last_raw.len();
                        let last = last_raw.trim();
                        let is_closing = open_len >= 3
                            && last.len() >= open_len
                            && last.bytes().all(|b| Some(b) == fence_byte)
                            && closing_line_start >= offset;
                        if is_closing {
                            let before_close = closing_line_start.saturating_sub(1);
                            if before_close > offset {
                                // Non-empty fenced block: hide `\n` + closing fence.
                                self.hidden.push(before_close..start + end.len());
                                body = offset..before_close;
                            } else {
                                // Empty fenced block: keep the editable blank line visible.
                                self.hidden.push(closing_line_start..start + end.len());
                                body = offset..closing_line_start;
                            }
                        } else {
                            body = offset..start + end.len();
                        }
                    }
                }
                let tokens = if let Some(lang) = lang
                    && body.start < body.end
                    && body.end <= source.len()
                {
                    let mut toks = syntax::highlight(&source[body.clone()], lang);
                    for tok in &mut toks {
                        tok.start += body.start;
                        tok.end += body.start;
                    }
                    toks
                } else {
                    Vec::new()
                };
                self.code_blocks.push(CodeBlock { body, tokens });
                Kind::Code
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(end) = find_label_end(raw)
                    && (raw[end..].starts_with("](") || raw[end..].starts_with("]["))
                {
                    let body = start + 1..start + end;
                    if !body.is_empty() {
                        self.inline.push(Inline {
                            outer: r.clone(),
                            body: body.clone(),
                            kind: Kind::Link,
                        });
                        if let Some(url) = allowed_link_url(dest_url) {
                            self.links.push((body, url));
                        }
                    }
                } else if raw.starts_with('[')
                    && let Some(end) = find_label_end(raw)
                    && let Some(url) = allowed_link_url(dest_url)
                {
                    let body = start + 1..start + end;
                    if !body.is_empty() {
                        self.links.push((body, url));
                    }
                } else if let Some(url) = allowed_link_url(dest_url) {
                    self.links.push((r.clone(), url));
                }
                Kind::Link
            }
            Event::Start(Tag::Image { .. }) => {
                if raw.starts_with('!')
                    && let Some(rel) = find_label_end(&raw[1..])
                {
                    let end = 1 + rel;
                    if raw[end..].starts_with("](") || raw[end..].starts_with("][") {
                        self.inline.push(Inline {
                            outer: r.clone(),
                            body: start + 2..start + end,
                            kind: Kind::Image,
                        });
                    }
                }
                Kind::Image
            }
            Event::Rule => {
                let rule_end = trim_trailing_newlines(source, r.clone()).end;
                if rule_end > start {
                    self.replacements.push((start..rule_end, RULE_TEXT));
                }
                Kind::Rule
            }
            Event::Start(Tag::Item) => {
                self.task_stack.push(None);
                if raw.starts_with(['-', '*', '+']) {
                    if raw.as_bytes().get(1).is_some_and(|b| matches!(b, b' ' | b'\t'))
                        && raw
                            .get(2..5)
                            .is_some_and(|v| matches!(v, "[ ]" | "[x]" | "[X]"))
                    {
                        self.hide_block_prefix(start..start + 2);
                    } else {
                        self.replacements.push((start..start + 1, "•"));
                        self.markers.push(start..start + 1);
                    }
                } else if let Some(len) = is_ordered_marker(raw) {
                    self.markers.push(start..start + len);
                }
                return None;
            }
            Event::End(TagEnd::Item) => {
                if let Some(Some(text_start)) = self.task_stack.pop()
                    && text_start < r.end
                    && r.end <= source.len()
                {
                    let slice = &source[text_start..r.end];
                    let line_end = slice
                        .find('\n')
                        .map_or(r.end, |n| text_start + n);
                    let trimmed_end = source[text_start..line_end].trim_end_matches('\r').len();
                    if trimmed_end > 0 {
                        self.done_tasks.push(text_start..text_start + trimmed_end);
                    }
                }
                return None;
            }
            Event::TaskListMarker(done) => {
                self.task_markers.push((r.clone(), *done));
                self.replacements.push((r.clone(), if *done { "☑" } else { "☐" }));
                self.block_prefixes.push(r.clone());
                let after = source[r.end..]
                    .bytes()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
                if after > 0 {
                    self.block_prefixes.push(r.end..r.end + after);
                }
                if *done
                    && let Some(slot) = self.task_stack.last_mut()
                {
                    *slot = Some(r.end + after);
                }
                return None;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                let outer_quote = self.quote_depth == 0;
                self.quote_depth += 1;
                if outer_quote {
                    let mut pos = start;
                    for line in raw.split_inclusive('\n') {
                        let mut i = line.bytes().take_while(|&b| b == b' ').count().min(3);
                        let mut found = false;
                        while i < line.len() && line.as_bytes()[i] == b'>' {
                            found = true;
                            i += 1;
                            if i < line.len() && matches!(line.as_bytes()[i], b' ' | b'\t') {
                                i += 1;
                            }
                        }
                        if found {
                            self.hide_block_prefix(pos..pos + i);
                        }
                        pos += line.len();
                    }
                    let fill = trim_trailing_newlines(source, r.clone());
                    if fill.start < fill.end {
                        self.quotes.push(fill);
                    }
                }
                Kind::Quote
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
                return None;
            }
            _ => return None,
        };
        let n = match kind {
            Kind::Italic => 1,
            Kind::Bold => 2,
            Kind::Strike => {
                if raw.starts_with("~~") {
                    2
                } else {
                    1
                }
            }
            Kind::InlineCode => raw.bytes().take_while(|b| *b == b'`').count(),
            _ => 0,
        };
        if n > 0 {
            self.paired(r, n, kind);
        }
        Some(kind)
    }

    fn enclosing(&self, te: &TextEdit, kind: Kind) -> Option<&Inline> {
        let (a, b) = te.range();
        self.inline.iter().rev().find(|m| {
            m.kind == kind
                && a >= m.outer.start
                && b <= m.outer.end
                && (a != b || (a >= m.body.start && a <= m.body.end))
        })
    }

    pub(super) fn active(&self, te: &TextEdit, action: Action) -> bool {
        if let Some(kind) = action.kind() {
            return self.enclosing(te, kind).is_some();
        }
        match action {
            Action::Prefix(prefix) => {
                let line = current_line(&te.text, te.focus);
                let trimmed = line.trim_start();
                match prefix {
                    "# " | "## " | "### " => trimmed.starts_with(prefix),
                    "- " => {
                        trimmed.starts_with("- ")
                            || trimmed.starts_with("* ")
                            || trimmed.starts_with("+ ")
                    }
                    "1. " => is_ordered_marker(trimmed).is_some(),
                    "> " => trimmed == ">" || trimmed.starts_with("> ") || trimmed.starts_with(">\t"),
                    _ => false,
                }
            }
            Action::Fence => self
                .code_blocks
                .iter()
                .any(|b| te.focus >= b.body.start && te.focus <= b.body.end),
            _ => false,
        }
    }

    pub(super) fn format(&self, te: &mut TextEdit, action: Action) {
        if let Some(kind) = action.kind()
            && let Some(mark) = self.enclosing(te, kind)
        {
            if kind == Kind::Link {
                te.set_selection(mark.body.end + 2, mark.outer.end.saturating_sub(1));
                return;
            }
            let (a, b) = te.range();
            if a == b && a == mark.body.end {
                te.set_caret(mark.outer.end);
                return;
            }
            let content = te.text[mark.body.clone()].to_owned();
            let map = |pos: usize| {
                mark.outer.start + pos.clamp(mark.body.start, mark.body.end) - mark.body.start
            };
            te.set_selection(mark.outer.start, mark.outer.end);
            te.insert(&content);
            te.set_selection(map(a), map(b));
            return;
        }
        // A selection made by dragging to a styled run's edge can include
        // exactly one of the two hidden delimiters. Balance it before wrapping.
        let (mut a, mut b) = te.range();
        if a != b && matches!(action, Action::Wrap(_) | Action::Link) {
            for mark in self.inline.iter().rev() {
                if a <= mark.body.start && b >= mark.body.end {
                    if a == mark.body.start {
                        a = mark.outer.start;
                    }
                    if b == mark.body.end {
                        b = mark.outer.end;
                    }
                }
            }
            // Strip redundant inner delimiters of the same style so bolding a
            // paragraph that already contains **bold** doesn't emit **...**...**...**.
            if let Some(kind @ (Kind::Bold | Kind::Italic | Kind::Strike)) = action.kind() {
                let mut removals: Vec<Range<usize>> = Vec::new();
                for mark in &self.inline {
                    if mark.kind == kind && mark.outer.start >= a && mark.outer.end <= b {
                        removals.push(mark.outer.start..mark.body.start);
                        removals.push(mark.body.end..mark.outer.end);
                    }
                }
                if !removals.is_empty() {
                    removals.sort_by_key(|r| std::cmp::Reverse(r.start));
                    removals.dedup();
                    let mut text = te.text[a..b].to_owned();
                    let mut removed = 0usize;
                    for r in removals {
                        text.drain(r.start - a..r.end - a);
                        removed += r.len();
                    }
                    te.set_selection(a, b);
                    te.insert(&text);
                    b -= removed;
                }
            }
            te.set_selection(a, b);
        }
        apply(te, action);
    }

    pub(super) fn decorate(
        &self,
        editor: El,
        te: &TextEdit,
        t: &Theme,
        styles: &[(Range<usize>, Kind)],
        scale: f32,
    ) -> El {
        let mut hidden = self.hidden.clone();
        let mut replacements = self.replacements.clone();
        for item in self
            .inline
            .iter()
            .filter(|m| matches!(m.kind, Kind::Link | Kind::Image))
        {
            // Reveal the destination while editing a URL inserted by the toolbar.
            if te.focus > item.body.end && te.focus < item.outer.end {
                continue;
            }
            if item.kind == Kind::Image {
                replacements.push((item.outer.start..item.body.start, "Image: "));
                hidden.push(item.body.end..item.outer.end);
            } else {
                hidden.extend([
                    item.outer.start..item.body.start,
                    item.body.end..item.outer.end,
                ]);
            }
        }
        let mut strikes = Vec::new();
        let code = if t.light {
            color("#146650")
        } else {
            color("#9ed6c3")
        };
        let rs = rich_style(t);
        let mut spans = Vec::with_capacity(styles.len() + self.markers.len() + self.done_tasks.len());
        for (r, k) in styles {
            let span = rune::Span::new(r.start, r.end);
            spans.push(match k {
                Kind::Heading(n) => span.weight(650.).size(
                    scale
                        * match n {
                            1 => 30.,
                            2 => 24.,
                            3 => 20.,
                            _ => 17.,
                        },
                ),
                Kind::Bold => span.weight(690.),
                Kind::Italic => span.italic(),
                Kind::Strike => {
                    strikes.push((r.start, r.end, Some(t.muted)));
                    span.color(t.muted)
                }
                Kind::Code => span.mono().size(14.5 * scale).color(t.ink),
                Kind::InlineCode => span
                    .mono()
                    .size(14.5 * scale)
                    .color(code)
                    .bg(rs.code_bg, 2.),
                Kind::Link => span.color(rs.link).underline(rs.link),
                Kind::Image => span.color(t.muted),
                Kind::Quote => span.color(t.muted).italic(),
                Kind::Rule => span.color(if t.light {
                    color("#0f111a33")
                } else {
                    color("#ffffff33")
                }),
            });
        }
        for r in &self.markers {
            spans.push(rune::Span::new(r.start, r.end).color(t.soft));
        }
        for r in &self.done_tasks {
            strikes.push((r.start, r.end, Some(t.soft)));
            spans.push(rune::Span::new(r.start, r.end).color(t.soft));
        }
        let mut line_fills =
            Vec::with_capacity(self.code_blocks.len() + self.quotes.len());
        for block in &self.code_blocks {
            if block.body.start < block.body.end {
                line_fills.push(
                    rune::LineFill::new(block.body.start, block.body.end)
                        .bg(rs.code_block_bg)
                        .radius(8.)
                        .outset(10., 6.),
                );
            }
            for tok in &block.tokens {
                if tok.start < tok.end && tok.end <= te.text.len() {
                    spans.push(
                        rune::Span::new(tok.start, tok.end)
                            .mono()
                            .size(14.5 * scale)
                            .color(syntax::token_color(tok.kind, t)),
                    );
                }
            }
        }
        for quote in &self.quotes {
            line_fills.push(
                rune::LineFill::new(quote.start, quote.end)
                    .left_bar(2.5, rs.quote_bar)
                    .outset(8., 2.),
            );
        }
        editor
            .conceal(hidden)
            .replace_ranges(replacements)
            .line_fills(line_fills)
            .spans(spans)
            .strikes(strikes)
    }
}

impl Action {
    fn kind(self) -> Option<Kind> {
        Some(match self {
            Action::Wrap("**") => Kind::Bold,
            Action::Wrap("*") => Kind::Italic,
            Action::Wrap("~~") => Kind::Strike,
            Action::Wrap("`") => Kind::InlineCode,
            Action::Link => Kind::Link,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_visual(source: &str) -> Markdown {
        let mut md = Markdown {
            mode: Mode::Write,
            ..Default::default()
        };
        md.update(source);
        md
    }

    #[test]
    fn snap_caret_skips_leading_block_prefix_only() {
        for (source, expected) in [
            ("# Title", 2),
            ("##   Heading", 5),
            ("> Quoted line", 2),
            ("- [x] Done", 6),
            ("```rust\nfn main() {}", 8),
            ("**Bold** text", 0),
            ("Plain text", 0),
        ] {
            let md = parse_visual(source);
            let mut te = TextEdit::new(source);
            te.set_caret(0);
            md.visual.snap_caret(&mut te);
            assert_eq!(te.focus, expected, "source={source:?}");
        }
    }

    #[test]
    fn empty_fenced_code_block_keeps_editable_line_visible() {
        let source = "```\n\n```";
        let md = parse_visual(source);
        let te = TextEdit::new(source).with_concealed(md.visual.hidden.clone());
        assert_eq!(te.display().0, "\n");
        assert_eq!(md.visual.code_blocks.len(), 1);
        assert_eq!(md.visual.code_blocks[0].body, 4..5);
    }

    #[test]
    fn active_reports_block_and_inline_state() {
        let source = "# Title\n\n> Quote\n\n- bullet\n\n2. ordered\n\n```rust\nlet x = 1;\n```\n";
        let md = parse_visual(source);
        let mut te = TextEdit::new(source);
        te.set_caret(2);
        assert!(md.visual.active(&te, Action::Prefix("# ")));
        assert!(!md.visual.active(&te, Action::Prefix("## ")));
        te.set_caret(11);
        assert!(md.visual.active(&te, Action::Prefix("> ")));
        te.set_caret(21);
        assert!(md.visual.active(&te, Action::Prefix("- ")));
        te.set_caret(31);
        assert!(md.visual.active(&te, Action::Prefix("1. ")));
        te.set_caret(50);
        assert!(md.visual.active(&te, Action::Fence));
        assert!(!md.visual.code_blocks[0].tokens.is_empty());
    }

    #[test]
    fn links_with_nested_brackets_and_images_and_rules_parse_cleanly() {
        let source = "See [foo `](` bar](https://example.org) and ![pic](a.png)\n\n---\n";
        let md = parse_visual(source);
        let link = md.visual.inline.iter().find(|m| m.kind == Kind::Link).unwrap();
        assert_eq!(&source[link.body.clone()], "foo `](` bar");
        let img = md.visual.inline.iter().find(|m| m.kind == Kind::Image).unwrap();
        assert_eq!(&source[img.body.clone()], "pic");
        assert!(md.visual.replacements.iter().any(|(r, s)| &source[r.clone()] == "---" && *s == RULE_TEXT));
    }

    #[test]
    fn blockquote_hides_markers_without_italic_glyph_replacement() {
        let source = "> First\n> Second\n\nAfter";
        let md = parse_visual(source);
        assert!(md.visual.replacements.is_empty());
        assert_eq!(md.visual.quotes, vec![0..16]);
        let te = TextEdit::new(source).with_concealed(md.visual.hidden.clone());
        assert_eq!(te.display().0, "First\nSecond\n\nAfter");
    }

    #[test]
    fn completed_task_only_strikes_its_own_line() {
        let source = "- [x] Parent\n  - [ ] Child\n";
        let md = parse_visual(source);
        assert_eq!(md.visual.done_tasks.len(), 1);
        assert_eq!(&source[md.visual.done_tasks[0].clone()], "Parent");
    }

    #[test]
    fn wrapping_selection_strips_nested_same_kind_delimiters() {
        let source = "We make **better coffee** when we *slow down*.";
        let md = parse_visual(source);
        let mut te = TextEdit::new(source);
        te.set_selection(0, source.len());
        md.visual.format(&mut te, Action::Wrap("**"));
        assert_eq!(te.text, "**We make better coffee when we *slow down*.**");
    }

    #[test]
    fn toggling_task_marker_flips_checkbox_and_keeps_selection() {
        let source = "- [ ] Todo\n- [x] Done";
        let md = parse_visual(source);
        let mut te = TextEdit::new(source);
        te.set_caret(source.len());
        assert!(md.visual.toggle_task_at(&mut te, 2));
        assert_eq!(te.text, "- [x] Todo\n- [x] Done");
        assert_eq!(te.focus, source.len());
        assert!(!md.visual.toggle_task_at(&mut te, 8));
    }

    #[test]
    fn link_url_at_resolves_inline_and_reference_links_and_filters_schemes() {
        let source = "Visit [site](https://example.org), [ref][r], [bad](javascript:alert(1)).\n\n[r]: mailto:a@b.test\n";
        let md = parse_visual(source);
        assert_eq!(
            md.visual.link_url_at(8).as_deref(),
            Some("https://example.org")
        );
        let ref_pos = source.find("ref").unwrap();
        assert_eq!(
            md.visual.link_url_at(ref_pos).as_deref(),
            Some("mailto:a@b.test")
        );
        let bad_pos = source.find("bad").unwrap();
        assert_eq!(md.visual.link_url_at(bad_pos), None);
    }
}
