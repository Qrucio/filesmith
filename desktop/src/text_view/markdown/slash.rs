//! Notion-style `/` command menu for Markdown editing (Visual, Source, and Split).
use super::*;

const MENU_W: f32 = 276.;
const ROW_H: f32 = 40.;
const PAD: f32 = 5.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    H1,
    H2,
    H3,
    Bullet,
    Numbered,
    Task,
    Quote,
    CodeBlock,
    Divider,
    Link,
}

struct Item {
    cmd: Command,
    label: &'static str,
    desc: &'static str,
    keywords: &'static [&'static str],
    hint: &'static str,
}

const ITEMS: &[Item] = &[
    Item {
        cmd: Command::H1,
        label: "Heading 1",
        desc: "Big section heading",
        keywords: &["h1", "heading", "title", "header"],
        hint: "#",
    },
    Item {
        cmd: Command::H2,
        label: "Heading 2",
        desc: "Medium section heading",
        keywords: &["h2", "heading", "subtitle", "header"],
        hint: "##",
    },
    Item {
        cmd: Command::H3,
        label: "Heading 3",
        desc: "Small section heading",
        keywords: &["h3", "heading", "header"],
        hint: "###",
    },
    Item {
        cmd: Command::Bullet,
        label: "Bullet list",
        desc: "Simple bulleted list",
        keywords: &["bullet", "list", "ul", "dash"],
        hint: "-",
    },
    Item {
        cmd: Command::Numbered,
        label: "Numbered list",
        desc: "List with numbering",
        keywords: &["numbered", "ordered", "list", "ol", "number"],
        hint: "1.",
    },
    Item {
        cmd: Command::Task,
        label: "Task list",
        desc: "Checkboxes to track work",
        keywords: &["task", "todo", "checkbox", "check", "list"],
        hint: "[]",
    },
    Item {
        cmd: Command::Quote,
        label: "Quote",
        desc: "Capture a quotation",
        keywords: &["quote", "blockquote", "callout"],
        hint: ">",
    },
    Item {
        cmd: Command::CodeBlock,
        label: "Code block",
        desc: "Fenced block with highlighting",
        keywords: &["code", "codeblock", "fence", "snippet", "pre"],
        hint: "```",
    },
    Item {
        cmd: Command::Divider,
        label: "Divider",
        desc: "Visually separate sections",
        keywords: &["divider", "hr", "rule", "line", "separator"],
        hint: "---",
    },
    Item {
        cmd: Command::Link,
        label: "Link",
        desc: "Insert a clickable link",
        keywords: &["link", "url", "href"],
        hint: "[]()",
    },
];

#[derive(Clone, Debug, Default)]
pub(in crate::text_view) struct SlashState {
    selected: usize,
    dismissed_at: Option<usize>,
    last_query: Option<(usize, String)>,
    anchor: Option<[f32; 4]>,
    origin: [f32; 2],
}

impl SlashState {
    pub(in crate::text_view) fn set_origin(&mut self, x: f32, y: f32) -> bool {
        let next = [x, y];
        if (self.origin[0] - next[0]).abs() < 0.5 && (self.origin[1] - next[1]).abs() < 0.5 {
            return false;
        }
        self.origin = next;
        true
    }

    pub(super) fn capture_caret(&mut self, rect: Option<[f32; 4]>, is_slash: bool) {
        if let Some(rect) = rect
            && (is_slash || self.anchor.is_none())
        {
            self.anchor = Some(rect);
        }
    }

    pub(super) fn reset_anchor(&mut self) {
        self.anchor = None;
    }

    pub(super) fn clear(&mut self) {
        self.selected = 0;
        self.dismissed_at = None;
        self.last_query = None;
        self.anchor = None;
    }

    pub(super) fn sync(&mut self, te: &TextEdit, in_code: bool) {
        let Some((slash_byte, query)) = detect_query(&te.text, te.focus, te.anchor, in_code) else {
            self.selected = 0;
            self.last_query = None;
            self.dismissed_at = None;
            self.anchor = None;
            return;
        };
        if self.dismissed_at.is_some_and(|at| at != slash_byte) {
            self.dismissed_at = None;
        }
        let changed = self
            .last_query
            .as_ref()
            .is_none_or(|(at, q)| *at != slash_byte || q != query);
        if changed {
            self.selected = 0;
            self.last_query = Some((slash_byte, query.to_owned()));
        }
    }

    fn active_query<'a>(
        &self,
        te: &'a TextEdit,
        in_code: bool,
    ) -> Option<(usize, &'a str, Vec<&'static Item>)> {
        let (slash_byte, query) = detect_query(&te.text, te.focus, te.anchor, in_code)?;
        if self.dismissed_at == Some(slash_byte) {
            return None;
        }
        let matches = matching(query);
        if matches.is_empty() {
            return None;
        }
        Some((slash_byte, query, matches))
    }

    pub(super) fn handle_key(
        &mut self,
        te: &mut TextEdit,
        in_code: bool,
        ev: &rune::KeyEvent,
    ) -> KeyResult {
        let Some((slash_byte, _query, matches)) = self.active_query(te, in_code) else {
            return KeyResult::Ignored;
        };
        let count = matches.len();
        let plain = !ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt;
        match ev.key {
            Key::Down if plain => {
                self.selected = (self.selected.min(count - 1) + 1) % count;
                KeyResult::Handled
            }
            Key::Up if plain => {
                self.selected = (self.selected.min(count - 1) + count - 1) % count;
                KeyResult::Handled
            }
            Key::Home if plain => {
                self.selected = 0;
                KeyResult::Handled
            }
            Key::End if plain => {
                self.selected = count - 1;
                KeyResult::Handled
            }
            Key::Escape => {
                self.dismissed_at = Some(slash_byte);
                KeyResult::Handled
            }
            Key::Enter | Key::Tab if plain && !ev.mods.shift => {
                let cmd = matches[self.selected.min(count - 1)].cmd;
                execute(te, slash_byte, te.focus, cmd);
                self.clear();
                KeyResult::Executed
            }
            _ => KeyResult::Ignored,
        }
    }
}

pub(super) enum KeyResult {
    Ignored,
    Handled,
    Executed,
}

/// Detect a `/query` token ending at `caret`, preceded by line start or
/// whitespace. Paths (`a/b`, `/tmp/foo`) and URLs (`https://`) never trigger.
fn detect_query(text: &str, caret: usize, anchor: usize, in_code: bool) -> Option<(usize, &str)> {
    if in_code || caret != anchor || caret > text.len() || !text.is_char_boundary(caret) {
        return None;
    }
    let before = &text[..caret];
    let line_start = before.rfind('\n').map_or(0, |n| n + 1);
    let line_before = &before[line_start..];
    let rel_slash = line_before.rfind('/')?;
    let slash_byte = line_start + rel_slash;
    if slash_byte > line_start {
        let prev = before[..slash_byte].chars().next_back()?;
        if !matches!(prev, ' ' | '\t') {
            return None;
        }
    }
    let query = &before[slash_byte + 1..];
    if query.len() > 20
        || !query
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    if matching(query).is_empty() {
        return None;
    }
    Some((slash_byte, query))
}

fn matching(query: &str) -> Vec<&'static Item> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return ITEMS.iter().collect();
    }
    let mut prefix = Vec::new();
    let mut sub = Vec::new();
    for item in ITEMS {
        let label = item.label.to_ascii_lowercase();
        let exact_kw = item.keywords.iter().any(|kw| kw.starts_with(&q));
        if label.starts_with(&q) || exact_kw {
            prefix.push(item);
        } else if label.contains(&q) || item.desc.to_ascii_lowercase().contains(&q) {
            sub.push(item);
        }
    }
    prefix.extend(sub);
    prefix
}

pub(super) fn execute(te: &mut TextEdit, slash_byte: usize, caret: usize, cmd: Command) {
    let line_start = te.text[..slash_byte].rfind('\n').map_or(0, |n| n + 1);
    let line_before = &te.text[line_start..slash_byte];
    let empty_before = line_before.trim().is_empty();
    let after = &te.text[caret..];
    let next_nl = after.find('\n');
    let line_after = next_nl.map_or(after, |n| &after[..n]);

    match cmd {
        Command::H1
        | Command::H2
        | Command::H3
        | Command::Bullet
        | Command::Numbered
        | Command::Task
        | Command::Quote => {
            let prefix = match cmd {
                Command::H1 => "# ",
                Command::H2 => "## ",
                Command::H3 => "### ",
                Command::Bullet => "- ",
                Command::Numbered => "1. ",
                Command::Task => "- [ ] ",
                Command::Quote => "> ",
                _ => unreachable!(),
            };
            te.set_selection(slash_byte, caret);
            if empty_before {
                te.insert(prefix);
            } else {
                te.insert("");
                apply(te, Action::Prefix(prefix));
            }
        }
        Command::CodeBlock => {
            let lead = if empty_before { "" } else { "\n" };
            let trail = if line_after.trim().is_empty() {
                ""
            } else {
                "\n"
            };
            let insertion = format!("{lead}```\n\n```{trail}");
            let caret_pos = slash_byte + lead.len() + 4;
            te.set_selection(slash_byte, caret);
            te.insert(&insertion);
            te.set_caret(caret_pos);
        }
        Command::Divider => {
            let lead = if empty_before { "" } else { "\n" };
            let trail = if next_nl.is_none() && line_after.trim().is_empty() {
                "\n\n"
            } else {
                "\n"
            };
            te.set_selection(slash_byte, caret);
            te.insert(&format!("{lead}---{trail}"));
        }
        Command::Link => {
            te.set_selection(slash_byte, caret);
            te.insert("[link](https://)");
            te.set_selection(slash_byte + 1, slash_byte + 5);
        }
    }
}

fn execute_doc(s: &mut State, id: u64, tx: &mut Tx, cmd: Command) {
    let Some(d) = s.doc_mut().filter(|d| d.id == id) else {
        return;
    };
    let (Some(te), Some(meta)) = (&mut d.body, &mut d.text_meta) else {
        return;
    };
    if meta.history_preview.is_some() {
        return;
    }
    let in_code = meta.markdown.in_code(te.focus);
    let Some((slash_byte, _, _)) = meta.markdown.slash.active_query(te, in_code) else {
        return;
    };
    execute(te, slash_byte, te.focus, cmd);
    meta.markdown.slash.clear();
    mark_dirty(s, id);
    tx.focus(format!("doc-body-{id}"), false);
}

fn item_icon<'a>(ic: &'a Icons, cmd: Command) -> (Option<&'static str>, Option<&'a Pixels>) {
    match cmd {
        Command::H1 => (Some("H1"), None),
        Command::H2 => (Some("H2"), None),
        Command::H3 => (Some("H3"), None),
        Command::Bullet => (None, Some(&ic.list)),
        Command::Numbered => (None, Some(&ic.list_ordered)),
        Command::Task => (None, Some(&ic.check)),
        Command::Quote => (None, Some(&ic.quote)),
        Command::CodeBlock => (None, Some(&ic.code_block)),
        Command::Divider => (None, Some(&ic.minus)),
        Command::Link => (None, Some(&ic.link)),
    }
}

pub(super) fn menu(
    s: &State,
    id: u64,
    te: &TextEdit,
    md: &Markdown,
    t: &Theme,
    body_w: f32,
    height: f32,
    inset: f32,
) -> Option<El> {
    let in_code = md.in_code(te.focus);
    let (_slash_byte, _query, matches) = md.slash.active_query(te, in_code)?;
    let selected = md.slash.selected.min(matches.len() - 1);
    let ic = &s.icons;

    let gap = 1.;
    let max_menu_h = (height - TOOLBAR_H - 20.).clamp(120., 460.);
    let natural_h =
        matches.len() as f32 * ROW_H + matches.len().saturating_sub(1) as f32 * gap + PAD * 2.;
    let menu_h = natural_h.min(max_menu_h);

    let (raw_x, raw_y, caret_h) = if let Some([cx, cy, _cw, ch]) = md.slash.anchor {
        (cx - md.slash.origin[0], cy - md.slash.origin[1], ch.max(20.))
    } else {
        (inset, TOOLBAR_H + 36., 24.)
    };
    let x = raw_x.clamp(12., (body_w - MENU_W - 12.).max(12.));
    let below = raw_y + caret_h + 6.;
    let y = if below + menu_h <= height - 10. || raw_y - 6. - menu_h < TOOLBAR_H + 6. {
        below.clamp(TOOLBAR_H + 6., (height - menu_h - 8.).max(TOOLBAR_H + 6.))
    } else {
        (raw_y - 6. - menu_h).max(TOOLBAR_H + 6.)
    };

    let mut list = col()
        .key("slash-list")
        .w_full()
        .max_h(menu_h - PAD * 2.)
        .gap(gap)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });

    for (idx, item) in matches.iter().enumerate() {
        let active = idx == selected;
        let (glyph, icon) = item_icon(ic, item.cmd);
        let badge_fill = if active {
            if t.light {
                color("#0f111a0f")
            } else {
                color("#ffffff14")
            }
        } else {
            t.bg
        };
        let mut badge = col()
            .size(28., 28.)
            .center()
            .radius(6.)
            .fill(badge_fill)
            .border(1., t.line);
        badge = if let Some(g) = glyph {
            badge.child(t.label(g, 11.5, 650., if active { t.ink } else { t.muted }))
        } else if let Some(px) = icon {
            badge.child(t.icon(px, 14.5, if active { t.ink } else { t.muted }))
        } else {
            badge
        };
        let cmd = item.cmd;
        list = list.child(
            row()
                .key(format!("slash-{idx}"))
                .role("button")
                .label(format!("{}, {}", item.label, item.desc))
                .checked(active)
                .keeps_text_selection()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(ROW_H)
                .px(8.)
                .gap(10.)
                .center_y()
                .radius(7.)
                .fill(if active {
                    t.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .hover(if active { t.active_bg } else { t.hover })
                .on_press(move |s: &mut State, tx: &mut Tx| execute_doc(s, id, tx, cmd))
                .child(badge)
                .child(
                    col()
                        .grow(1.)
                        .gap(1.)
                        .child(t.label(item.label, 13., 500., t.ink))
                        .child(t.label(item.desc, 11.5, 400., t.soft)),
                )
                .child(
                    rune::text(item.hint)
                        .font(
                            rune::TextStyle::new(11., 400.)
                                .family(rune::Family::Named("IBM Plex Mono"))
                                .lh(14.),
                        )
                        .color(t.soft),
                ),
        );
    }

    Some(
        ui::floating(
            col()
                .key("slash-menu")
                .label("Insert block")
                .w(MENU_W)
                .padding(PAD)
                .radius(10.)
                .fill(t.stage)
                .border(1., t.edge)
                .shadow(8., 28., color("#00000048"))
                .transition(
                    rune::Transition::offset(0., 4.).combined(rune::Transition::opacity()),
                )
                .transition_motion(ui::ease(0.11), ui::ease(0.08))
                .child(list),
        )
        .absolute(x.round(), y.round()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_query_triggers_only_at_line_start_or_after_space() {
        assert_eq!(detect_query("/", 1, 1, false), Some((0, "")));
        assert_eq!(detect_query("hello /h2", 9, 9, false), Some((6, "h2")));
        assert_eq!(detect_query("first\n/quo", 10, 10, false), Some((6, "quo")));
        // URLs, paths, words with slash, selections, and code stay ignored.
        assert_eq!(detect_query("https://", 8, 8, false), None);
        assert_eq!(detect_query("and/or", 6, 6, false), None);
        assert_eq!(detect_query("/tmp/foo", 8, 8, false), None);
        assert_eq!(detect_query("/xyzzy", 6, 6, false), None);
        assert_eq!(detect_query("/h1", 3, 0, false), None);
        assert_eq!(detect_query("/h1", 3, 3, true), None);
    }

    #[test]
    fn execute_replaces_query_with_expected_markdown() {
        let cases = [
            ("/h1", Command::H1, "# ", 2),
            ("/todo", Command::Task, "- [ ] ", 6),
            ("/quote", Command::Quote, "> ", 2),
            ("/code", Command::CodeBlock, "```\n\n```", 4),
            ("/hr", Command::Divider, "---\n\n", 5),
            ("Note /link", Command::Link, "Note [link](https://)", 10),
        ];
        for (input, cmd, expected, expected_focus) in cases {
            let mut te = TextEdit::new(input);
            te.set_caret(input.len());
            let caret = te.focus;
            let (slash_byte, _) = detect_query(&te.text, caret, te.anchor, false).unwrap();
            execute(&mut te, slash_byte, caret, cmd);
            assert_eq!(te.text, expected, "input={input:?}");
            assert_eq!(te.focus, expected_focus, "input={input:?}");
        }
    }

    #[test]
    fn slash_state_navigates_dismisses_and_executes() {
        let mut te = TextEdit::new("/h");
        te.set_caret(2);
        let mut slash = SlashState::default();
        slash.sync(&te, false);
        assert!(matches!(
            slash.handle_key(
                &mut te,
                false,
                &rune::KeyEvent {
                    key: Key::Down,
                    mods: rune::Mods::default()
                }
            ),
            KeyResult::Handled
        ));
        assert!(matches!(
            slash.handle_key(
                &mut te,
                false,
                &rune::KeyEvent {
                    key: Key::Enter,
                    mods: rune::Mods::default()
                }
            ),
            KeyResult::Executed
        ));
        assert_eq!(te.text, "## ");

        let mut te = TextEdit::new("/");
        te.set_caret(1);
        slash.sync(&te, false);
        assert!(matches!(
            slash.handle_key(
                &mut te,
                false,
                &rune::KeyEvent {
                    key: Key::End,
                    mods: rune::Mods::default()
                }
            ),
            KeyResult::Handled
        ));
        assert_eq!(slash.selected, ITEMS.len() - 1);
        assert!(matches!(
            slash.handle_key(
                &mut te,
                false,
                &rune::KeyEvent {
                    key: Key::Home,
                    mods: rune::Mods::default()
                }
            ),
            KeyResult::Handled
        ));
        assert_eq!(slash.selected, 0);
        assert!(matches!(
            slash.handle_key(
                &mut te,
                false,
                &rune::KeyEvent {
                    key: Key::Escape,
                    mods: rune::Mods::default()
                }
            ),
            KeyResult::Handled
        ));
        assert!(slash.active_query(&te, false).is_none());
    }
}
