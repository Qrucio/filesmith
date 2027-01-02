//! Main menu, quick-open menu and tab context actions share one keyboard model.
use super::*;

const MENU_W: f32 = 242.;
const PAD: f32 = 5.;
const ITEM_H: f32 = 30.;
const SEP_H: f32 = 9.;

const CLOSE_KEY: &str = if cfg!(target_os = "macos") {
    "⌘W"
} else {
    "Ctrl+W"
};
const REOPEN_KEY: &str = if cfg!(target_os = "macos") {
    "⌘⇧T"
} else {
    "Ctrl+Shift+T"
};
const OPEN_KEY: &str = if cfg!(target_os = "macos") {
    "⌘O"
} else {
    "Ctrl+O"
};
const PRINT_KEY: &str = if cfg!(target_os = "macos") {
    "⌘P"
} else {
    "Ctrl+P"
};
const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(target_os = "windows") {
    "Show in Explorer"
} else {
    "Show in folder"
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabMenu {
    source: Source,
    at: (f32, f32),
    cursor: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Main,
    Open,
    Context(Option<u64>),
}

impl TabMenu {
    pub(super) fn target(&self) -> Option<u64> {
        match self.source {
            Source::Context(id) => id,
            _ => None,
        }
    }

    pub(super) fn is_main(&self) -> bool {
        self.source == Source::Main
    }

    pub(super) fn is_open(&self) -> bool {
        self.source == Source::Open
    }

    fn items(&self, s: &State) -> Vec<Entry> {
        let mut list = entries(s, self.target());
        if self.is_main() {
            list.push(Entry::Separator);
            list.push(item(
                Action::Find,
                "Find file…",
                if cfg!(target_os = "macos") {
                    "⌘K"
                } else {
                    "Ctrl+K"
                },
                !s.docs.is_empty() || !s.closed.is_empty(),
            ));
            if let Some(d) = s.doc() {
                list.push(item(
                    Action::Print(d.id),
                    "Print…",
                    PRINT_KEY,
                    print::can_print(d),
                ));
            }
            list.extend([
                Entry::Separator,
                item(Action::Shortcuts, "Keyboard shortcuts", "F1", true),
            ]);
            if !cfg!(feature = "dev") {
                list.push(item(Action::Update, "Check for updates", "", true));
            }
        }
        list
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Find,
    Shortcuts,
    Update,
    OpenFiles,
    Stream,
    Note,
    NewArchive,
    Duplicate(u64),
    Print(u64),
    Reveal(u64),
    CopyLocation(u64),
    Close(u64),
    CloseOthers(u64),
    CloseRight(u64),
    CloseLeft(u64),
    ReopenClosed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Item {
        action: Action,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
    },
    Separator,
}

fn item(action: Action, label: &'static str, shortcut: &'static str, enabled: bool) -> Entry {
    Entry::Item {
        action,
        label,
        shortcut,
        enabled,
    }
}

fn entries(s: &State, target: Option<u64>) -> Vec<Entry> {
    let reopen = item(
        Action::ReopenClosed,
        if s.last_close_count() > 1 {
            "Reopen closed tabs"
        } else {
            "Reopen closed tab"
        },
        REOPEN_KEY,
        !s.closed.is_empty(),
    );
    let Some(id) = target else {
        let mut items = vec![
            item(Action::OpenFiles, "Open files…", OPEN_KEY, true),
            item(
                Action::Stream,
                "Open stream…",
                if cfg!(target_os = "macos") {
                    "⌘U"
                } else {
                    "Ctrl+U"
                },
                true,
            ),
            item(
                Action::Note,
                "New Markdown note…",
                if cfg!(target_os = "macos") {
                    "⌘N"
                } else {
                    "Ctrl+N"
                },
                true,
            ),
            item(Action::NewArchive, "New ZIP archive…", "", true),
        ];
        if !s.closed.is_empty() {
            items.extend([Entry::Separator, reopen]);
        }
        return items;
    };
    let Some(idx) = s.docs.iter().position(|d| d.id == id) else {
        return vec![];
    };
    let d = &s.docs[idx];
    let local = !d.video.remote() && d.path.is_some();
    let remote_url = d.video.remote() && d.video.url.is_some();
    let copy_label = if remote_url { "Copy link" } else { "Copy path" };
    let len = s.docs.len();
    vec![
        item(Action::Duplicate(id), "Duplicate", "", local),
        item(Action::Print(id), "Print…", PRINT_KEY, print::can_print(d)),
        item(Action::Reveal(id), REVEAL_LABEL, "", local),
        item(
            Action::CopyLocation(id),
            copy_label,
            "",
            local || remote_url,
        ),
        Entry::Separator,
        item(Action::Close(id), "Close", CLOSE_KEY, true),
        item(Action::CloseOthers(id), "Close other tabs", "", len > 1),
        item(
            Action::CloseRight(id),
            "Close tabs to the right",
            "",
            idx + 1 < len,
        ),
        item(Action::CloseLeft(id), "Close tabs to the left", "", idx > 0),
        Entry::Separator,
        reopen,
    ]
}

pub(super) fn show_main(s: &mut State, tx: &mut Tx) {
    show(s, Source::Main, (INSET, HEIGHT + 2.), tx);
}

pub(super) fn show_open(s: &mut State, tx: &mut Tx) {
    // Resolve the right edge at draw time so resizing keeps it anchored.
    show(s, Source::Open, (f32::INFINITY, HEIGHT + 2.), tx);
}

pub(super) fn open(s: &mut State, target: Option<u64>, press: rune::PointerPress, tx: &mut Tx) {
    show(s, Source::Context(target), (press.x, press.y), tx);
}

fn show(s: &mut State, source: Source, at: (f32, f32), tx: &mut Tx) {
    s.tab_drop = None;
    s.player.tracks_open = false;
    s.player.episodes_open = false;
    s.tab_menu = Some(TabMenu {
        source,
        at,
        cursor: None,
    });
    tx.focus("tab-context-menu", false);
    tx.animated();
}

pub(crate) fn close(s: &mut State) {
    s.tab_menu = None;
}

fn close_tx(s: &mut State, tx: &mut Tx) {
    s.tab_menu = None;
    s.focus_document(tx);
    tx.animated();
}

fn run(s: &mut State, action: Action, tx: &mut Tx) {
    s.tab_menu = None;
    match action {
        Action::Find => switcher::show(s, tx),
        Action::Shortcuts => {
            s.shortcuts = true;
            tx.animated();
        }
        Action::Update => {
            s.focus_document(tx);
            updater::start_check(s, true);
        }
        Action::OpenFiles => choose_files(s, tx),
        Action::Stream => cinema::show(s, tx),
        Action::Note => new_note(s, tx),
        Action::NewArchive => archive_view::create_new(s, tx),
        Action::Duplicate(id) => {
            s.duplicate_tab(id);
            s.reveal(tx);
        }
        Action::Print(id) => print::open_doc(s, id, tx),
        Action::Reveal(id) => {
            let Some(path) = s
                .docs
                .iter()
                .find(|d| d.id == id && !d.video.remote())
                .and_then(|d| d.path.clone())
            else {
                return;
            };
            if let Err(err) = tx.reveal_path(path) {
                s.message = err.to_string();
            }
        }
        Action::CopyLocation(id) => {
            let Some(d) = s.docs.iter().find(|d| d.id == id) else {
                return;
            };
            let value = if d.video.remote() {
                d.video.url.clone()
            } else {
                d.path.as_ref().map(|p| p.to_string_lossy().into_owned())
            };
            if let Some(value) = value {
                let label = if d.video.remote() {
                    "Link copied"
                } else {
                    "Path copied"
                };
                tx.copy(value);
                s.focus_document(tx);
                feedback::copied(s, label, tx);
            }
        }
        Action::Close(id) => {
            if let Some(idx) = s.docs.iter().position(|d| d.id == id) {
                s.close_tab(idx);
                s.reveal(tx);
            }
        }
        Action::CloseOthers(id) => {
            s.close_other_tabs(id);
            s.reveal(tx);
        }
        Action::CloseRight(id) => {
            s.close_tabs_right(id);
            s.reveal(tx);
        }
        Action::CloseLeft(id) => {
            s.close_tabs_left(id);
            s.reveal(tx);
        }
        Action::ReopenClosed => {
            if !s.closed.is_empty() {
                s.reopen_tab();
                s.reveal(tx);
            }
        }
    }
}

fn enabled_indices(list: &[Entry]) -> Vec<usize> {
    list.iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e, Entry::Item { enabled: true, .. }).then_some(i))
        .collect()
}

fn step_cursor(list: &[Entry], current: Option<usize>, forward: bool) -> Option<usize> {
    let valid = enabled_indices(list);
    if valid.is_empty() {
        return None;
    }
    let next = match current.and_then(|c| valid.iter().position(|&i| i == c)) {
        Some(pos) if forward => (pos + 1) % valid.len(),
        Some(pos) => (pos + valid.len() - 1) % valid.len(),
        None if forward => 0,
        None => valid.len() - 1,
    };
    Some(valid[next])
}

pub(crate) fn on_key(s: &mut State, key: &Key, mods: rune::Mods, tx: &mut Tx) -> bool {
    let Some(menu) = s.tab_menu.as_ref() else {
        return false;
    };
    let list = menu.items(s);
    match key {
        Key::Escape => close_tx(s, tx),
        Key::Command('k') => run(s, Action::Find, tx),
        Key::Function(1) => run(s, Action::Shortcuts, tx),
        Key::Command('p') if !mods.shift => {
            if let Some(id) = menu.target().or_else(|| s.doc().map(|d| d.id))
                && s.docs
                    .iter()
                    .any(|d| d.id == id && print::can_print(d))
            {
                run(s, Action::Print(id), tx);
            }
        }
        Key::Command('o') => run(s, Action::OpenFiles, tx),
        Key::Command('u') => run(s, Action::Stream, tx),
        Key::Command('n') => run(s, Action::Note, tx),
        Key::Command('t') if mods.shift && !s.closed.is_empty() => run(s, Action::ReopenClosed, tx),
        Key::Down | Key::Up | Key::Home | Key::End => {
            let next = match key {
                Key::Home => enabled_indices(&list).first().copied(),
                Key::End => enabled_indices(&list).last().copied(),
                _ => step_cursor(&list, menu.cursor, matches!(key, Key::Down)),
            };
            if let Some(m) = s.tab_menu.as_mut() {
                m.cursor = next;
                if let Some(i) = next {
                    tx.scroll_into_view(format!("tab-menu-{i}"));
                }
            }
        }
        Key::Enter | Key::Text(_)
            if matches!(key, Key::Enter) || matches!(key, Key::Text(ch) if ch == " ") =>
        {
            let picked =
                s.tab_menu
                    .as_ref()
                    .and_then(|m| m.cursor)
                    .and_then(|i| match list.get(i) {
                        Some(Entry::Item {
                            action,
                            enabled: true,
                            ..
                        }) => Some(*action),
                        _ => None,
                    });
            if let Some(action) = picked {
                run(s, action, tx);
            } else if matches!(key, Key::Enter) {
                close_tx(s, tx);
            }
        }
        Key::Command('q') => tx.request_quit(),
        _ => {}
    }
    true
}

fn menu_bounds(
    base_w: f32,
    menu_h: f32,
    item_h: f32,
    at: (f32, f32),
    w: f32,
    h: f32,
) -> (f32, f32, f32, f32, bool) {
    let chrome = PAD * 2. + 2.;
    let width = base_w.min((w - 16.).max(0.));
    let max_menu_h = (h - 16.).max(item_h + chrome);
    let scrolls = menu_h > max_menu_h;
    let visible_h = menu_h.min(max_menu_h);
    let left = at.0.clamp(8., (w - width - 8.).max(8.));
    let anchor_y = if at.1 < HEIGHT { HEIGHT + 2. } else { at.1 };
    let top = anchor_y.clamp(8., (h - visible_h - 8.).max(8.));
    let list_max_h = (max_menu_h - chrome).max(item_h);
    (left, top, width, list_max_h, scrolls)
}

pub(crate) fn overlay(s: &State, t: &Theme, w: f32, h: f32) -> Option<El> {
    let menu = s.tab_menu.as_ref()?;
    let list = menu.items(s);
    if list.is_empty() {
        return None;
    }
    let is_top_menu = menu.target().is_none();
    let item_height = if is_top_menu { 36. } else { ITEM_H };
    let menu_h = list.iter().fold(PAD * 2. + 2., |acc, e| {
        acc + match e {
            Entry::Item { .. } => item_height,
            Entry::Separator => SEP_H,
        }
    });
    let base_width = if is_top_menu { 282. } else { MENU_W };
    let (left, top, width, list_max_h, scrolls) =
        menu_bounds(base_width, menu_h, item_height, menu.at, w, h);
    let anchor_y = if menu.at.1 < HEIGHT {
        HEIGHT + 2.
    } else {
        menu.at.1
    };
    let disabled_ink = color(if t.light { "#12131c4d" } else { "#f5f1eb4a" });
    let press_bg = color(if t.light { "#1013201f" } else { "#ffffff24" });
    let mut panel = ui::floating(col())
        .key("tab-context-menu")
        .role("menu")
        .label(if menu.is_main() {
            "Main menu"
        } else if is_top_menu {
            "Open"
        } else {
            "Tab actions"
        })
        .focusable(true)
        .no_focus_ring()
        .modal(true, close)
        .modal_secondary_repost(true)
        .modal_wheel_outside(true)
        .on_escape(close_tx)
        .origin(
            if left < menu.at.0 { 1. } else { 0. },
            if top < anchor_y { 1. } else { 0. },
        )
        .absolute(left, top)
        .w(width)
        .padding(PAD)
        .radius(10.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(
            8.,
            28.,
            color(if t.light { "#12131c24" } else { "#00000068" }),
        );
    let mut rows = if scrolls {
        col()
            .key("tab-menu-scroll")
            .w_full()
            .max_h(list_max_h)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_edge_fade(8.)
            .scroll_margin(4.)
    } else {
        col().w_full()
    };
    for (i, entry) in list.into_iter().enumerate() {
        match entry {
            Entry::Separator => {
                rows = rows.child(
                    col()
                        .w_full()
                        .h(SEP_H)
                        .px(6.)
                        .center_y()
                        .child(el().w_full().h(1.).fill(t.line)),
                );
            }
            Entry::Item {
                action,
                label,
                shortcut,
                enabled,
            } => {
                let highlighted = enabled && menu.cursor == Some(i);
                let mut item = row()
                    .key(format!("tab-menu-{i}"))
                    .role("menuitem")
                    .label(label)
                    .w_full()
                    .h(item_height)
                    .px(10.)
                    .gap(if is_top_menu { 10. } else { 12. })
                    .center_y()
                    .radius(6.)
                    .fill(if highlighted {
                        t.active_bg
                    } else {
                        Color::TRANSPARENT
                    });
                if is_top_menu {
                    let icon = match action {
                        Action::Find => &s.icons.search,
                        Action::Print(_) => &s.icons.printer,
                        Action::Shortcuts => &s.icons.keyboard,
                        Action::Update => &s.icons.rotate_cw,
                        Action::OpenFiles => &s.icons.folder,
                        Action::Stream => &s.icons.link,
                        Action::Note => &s.icons.file_text,
                        _ => &s.icons.history,
                    };
                    item = item.child(t.icon(
                        icon,
                        16.,
                        if !enabled {
                            disabled_ink
                        } else if highlighted {
                            t.ink
                        } else {
                            t.muted
                        },
                    ));
                }
                item = item.child(
                    t.label(
                        label,
                        if is_top_menu { 14. } else { 13. },
                        400.,
                        if enabled { t.ink } else { disabled_ink },
                    )
                    .grow(1.)
                    .truncate_middle(),
                );
                if !shortcut.is_empty() {
                    item = item.child(t.label(
                        shortcut,
                        12.,
                        400.,
                        if enabled { t.soft } else { disabled_ink },
                    ));
                }
                if enabled {
                    item = item
                        .cursor(Cursor::Pointer)
                        .hover(t.active_bg)
                        .press(press_bg)
                        .on_hover_change(move |s: &mut State, over, tx| {
                            let Some(m) = s.tab_menu.as_mut() else {
                                tx.live_only();
                                return;
                            };
                            let next = if over {
                                Some(i)
                            } else if m.cursor == Some(i) {
                                None
                            } else {
                                m.cursor
                            };
                            if m.cursor == next {
                                tx.live_only();
                            } else {
                                m.cursor = next;
                            }
                        })
                        .on_press(move |s: &mut State, tx: &mut Tx| run(s, action, tx));
                } else {
                    item = item.disabled(true);
                }
                rows = rows.child(item);
            }
        }
    }
    panel = panel.child(rows);
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state(names: &[&str]) -> (tempfile::TempDir, State) {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<_> = names.iter().map(|name| dir.path().join(name)).collect();
        for f in &files {
            std::fs::write(f, b"").unwrap();
        }
        let mut s = State::new();
        s.open_external(&files);
        (dir, s)
    }

    fn enabled(s: &State, target: Option<u64>, label: &str) -> bool {
        entries(s, target).into_iter().any(|e| match e {
            Entry::Item {
                label: l, enabled, ..
            } if l == label => enabled,
            _ => false,
        })
    }

    fn has_label(s: &State, target: Option<u64>, label: &str) -> bool {
        entries(s, target)
            .into_iter()
            .any(|e| matches!(e, Entry::Item { label: l, .. } if l == label))
    }

    #[test]
    fn main_menu_targets_the_active_document_and_keeps_quick_open_separate() {
        let (_dir, mut s) = sample_state(&["a.jpg"]);
        s.docs[0].loading = false;
        let mut tx = Tx::default();
        show_main(&mut s, &mut tx);
        let menu = s.tab_menu.as_ref().unwrap();
        assert!(menu.is_main());
        assert_eq!(menu.at, (INSET, HEIGHT + 2.));
        let list = menu.items(&s);
        let has = |wanted| {
            list.iter().any(
                |e| matches!(e, Entry::Item { action, enabled: true, .. } if *action == wanted),
            )
        };
        assert!(has(Action::Print(s.docs[0].id)));
        assert!(has(Action::Find));
        assert!(has(Action::Shortcuts));
        assert_eq!(has(Action::Update), !cfg!(feature = "dev"));
        on_key(&mut s, &Key::Command('k'), rune::Mods::default(), &mut tx);
        assert!(s.tab_menu.is_none() && s.switcher.is_some());
        switcher::dismiss(&mut s, &mut tx);
        show_open(&mut s, &mut tx);
        let menu = s.tab_menu.as_ref().unwrap();
        assert!(menu.is_open());
        assert_eq!(menu.at, (f32::INFINITY, HEIGHT + 2.));
        assert_eq!(menu.items(&s), entries(&s, None));
    }

    #[test]
    fn menu_enables_actions_for_position_and_source() {
        let (_dir, mut s) = sample_state(&["a.pdf", "b.jpg", "c.txt"]);
        let ids: Vec<_> = s.docs.iter().map(|d| d.id).collect();

        // First tab: cannot close left, can close right and others, nothing closed yet.
        assert!(enabled(&s, Some(ids[0]), "Duplicate"));
        assert!(has_label(&s, Some(ids[0]), "Print…"));
        assert!(enabled(&s, Some(ids[0]), REVEAL_LABEL));
        assert!(enabled(&s, Some(ids[0]), "Copy path"));
        assert!(enabled(&s, Some(ids[0]), "Close"));
        assert!(enabled(&s, Some(ids[0]), "Close other tabs"));
        assert!(enabled(&s, Some(ids[0]), "Close tabs to the right"));
        assert!(!enabled(&s, Some(ids[0]), "Close tabs to the left"));
        assert!(!enabled(&s, Some(ids[0]), "Reopen closed tab"));

        // Middle tab: both sides enabled.
        assert!(enabled(&s, Some(ids[1]), "Close tabs to the right"));
        assert!(enabled(&s, Some(ids[1]), "Close tabs to the left"));

        // Last tab: cannot close right, can close left.
        assert!(!enabled(&s, Some(ids[2]), "Close tabs to the right"));
        assert!(enabled(&s, Some(ids[2]), "Close tabs to the left"));

        // Remote URL tab: Duplicate and Reveal disabled, Copy link enabled.
        s.docs[1].video.url = Some("https://example.test/video.mp4".into());
        assert!(!enabled(&s, Some(ids[1]), "Duplicate"));
        assert!(!enabled(&s, Some(ids[1]), REVEAL_LABEL));
        assert!(has_label(&s, Some(ids[1]), "Copy link"));
        assert!(enabled(&s, Some(ids[1]), "Copy link"));

        // Empty tab bar menu enables reopen only when history exists.
        assert!(enabled(&s, None, "Open files…"));
        assert!(!enabled(&s, None, "Reopen closed tab"));
        s.close_tab(2);
        assert!(enabled(&s, None, "Reopen closed tab"));
        assert!(enabled(&s, Some(ids[0]), "Reopen closed tab"));
    }

    #[test]
    fn close_other_right_and_left_preserve_reopen_order_and_active_generation() {
        let (_dir, mut s) = sample_state(&["a.pdf", "b.pdf", "c.pdf", "d.pdf"]);
        let names = |s: &State| s.docs.iter().map(Doc::source_name).collect::<Vec<_>>();

        // Closing others around active tab keeps decoder generation intact.
        s.select_tab(1);
        let gen_before = s.generation;
        let b_id = s.docs[1].id;
        s.close_other_tabs(b_id);
        assert_eq!(names(&s), ["b.pdf"]);
        assert_eq!(s.active, Some(0));
        assert_eq!(s.generation, gen_before);
        assert_eq!(s.last_close_count(), 3);
        s.reopen_tab();
        assert_eq!(s.active, Some(1));
        assert_eq!(s.generation, gen_before);
        assert_eq!(names(&s), ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]);

        // Closing tabs to the right when active tab is to the right activates the target.
        s.select_tab(3);
        let b_id = s.docs[1].id;
        s.close_tabs_right(b_id);
        assert_eq!(names(&s), ["a.pdf", "b.pdf"]);
        assert_eq!(s.active, Some(1));
        s.reopen_tab();
        assert_eq!(s.active, Some(3));
        assert_eq!(names(&s), ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]);

        // Closing tabs to the left when active tab is to the right preserves it.
        s.select_tab(3);
        let gen_before = s.generation;
        let c_id = s.docs[2].id;
        s.close_tabs_left(c_id);
        assert_eq!(names(&s), ["c.pdf", "d.pdf"]);
        assert_eq!(s.active, Some(1));
        assert_eq!(s.generation, gen_before);
        s.reopen_tab();
        assert_eq!(s.active, Some(3));
        assert_eq!(names(&s), ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]);
    }

    #[test]
    fn group_reopen_skips_missing_files_and_keeps_the_right_selection() {
        let (dir, mut s) = sample_state(&["a.pdf", "b.pdf", "c.pdf", "d.pdf"]);
        s.select_tab(3);
        s.close_other_tabs(s.docs[1].id);
        std::fs::remove_file(dir.path().join("a.pdf")).unwrap();
        s.reopen_tab();
        assert_eq!(
            s.docs.iter().map(Doc::source_name).collect::<Vec<_>>(),
            ["b.pdf", "c.pdf", "d.pdf"]
        );
        assert_eq!(s.active, Some(2));
        assert!(s.message.contains("a.pdf"));
    }

    #[test]
    fn reopen_group_reuses_manual_opens_but_preserves_deliberate_duplicates() {
        let (dir, mut s) = sample_state(&["a.pdf", "b.pdf", "c.pdf"]);
        s.duplicate_tab(s.docs[1].id);
        s.close_other_tabs(s.docs[0].id);
        s.open_external(&[dir.path().join("b.pdf")]);
        let id = s.doc().unwrap().id;
        s.reopen_tab();
        assert_eq!(
            s.docs.iter().map(Doc::source_name).collect::<Vec<_>>(),
            ["a.pdf", "b.pdf", "b.pdf", "c.pdf"]
        );
        assert_eq!(s.docs[1].id, id);
        assert_eq!(s.active, Some(2));
    }

    #[test]
    fn large_close_is_one_action_and_older_groups_are_never_split() {
        let names = (0..16).map(|i| format!("{i}.pdf")).collect::<Vec<_>>();
        let (_dir, mut s) = sample_state(&names.iter().map(String::as_str).collect::<Vec<_>>());
        s.close_other_tabs(s.docs[0].id);
        assert_eq!(s.last_close_count(), 15);
        s.reopen_tab();
        assert_eq!(s.docs.len(), 16);
        s.close_tabs_right(s.docs[5].id);
        s.close_tabs_right(s.docs[1].id);
        assert_eq!(s.closed.len(), 4);
        s.reopen_tab();
        assert_eq!(s.docs.len(), 6);
        assert!(s.closed.is_empty());
    }

    #[test]
    fn duplicate_inserts_next_to_target_and_copies_reading_state() {
        let (_dir, mut s) = sample_state(&["a.pdf", "b.flac", "c.txt"]);
        s.docs[0].pdf_resume = Some((5, 0.4));
        s.docs[0].pdf_mode = PdfViewMode::Reflow;
        s.docs[0].pdf_reflow_size = 18.;
        let a_id = s.docs[0].id;
        s.duplicate_tab(a_id);
        assert_eq!(s.docs.len(), 4);
        assert_eq!(s.active, Some(1));
        assert_eq!(s.docs[1].source_name(), "a.pdf");
        assert_ne!(s.docs[1].id, a_id);
        assert_eq!(s.docs[1].pdf_resume, Some((5, 0.4)));
        assert!(s.docs[1].pdf_mode == PdfViewMode::Reflow);
        assert_eq!(s.docs[1].pdf_reflow_size, 18.);

        // Duplicating an audio file pauses the duplicate and marks multi-audio tabs.
        let b_id = s.docs[2].id;
        s.docs[2].time = 42.;
        s.duplicate_tab(b_id);
        assert_eq!(s.docs[3].time, 42.);
        assert!(s.docs[3].resume_paused);
        assert!(s.audio_tabs);

        // Remote tabs cannot be duplicated.
        let c_id = s.docs[4].id;
        s.docs[4].video.url = Some("https://example.test/stream.m3u8".into());
        let len = s.docs.len();
        s.duplicate_tab(c_id);
        assert_eq!(s.docs.len(), len);
    }

    #[test]
    fn keyboard_cursor_skips_separators_and_disabled_items() {
        let (_dir, s) = sample_state(&["a.pdf", "b.pdf"]);
        let id = s.docs[0].id;
        let list = entries(&s, Some(id));
        let mut cur = step_cursor(&list, None, true);
        assert!(matches!(
            list[cur.unwrap()],
            Entry::Item {
                action: Action::Duplicate(_),
                enabled: true,
                ..
            }
        ));
        cur = step_cursor(&list, None, false);
        assert!(matches!(
            list[cur.unwrap()],
            Entry::Item {
                action: Action::CloseRight(_),
                enabled: true,
                ..
            }
        ));
        // Next enabled forward wraps back to Duplicate.
        cur = step_cursor(&list, cur, true);
        assert!(matches!(
            list[cur.unwrap()],
            Entry::Item {
                action: Action::Duplicate(_),
                ..
            }
        ));
        // On last tab, CloseRight and ReopenClosed are disabled so Up lands on CloseLeft.
        let last_list = entries(&s, Some(s.docs[1].id));
        let last_cur = step_cursor(&last_list, None, false);
        assert!(matches!(
            last_list[last_cur.unwrap()],
            Entry::Item {
                action: Action::CloseLeft(_),
                enabled: true,
                ..
            }
        ));
    }

    #[test]
    fn menu_bounds_clamps_narrow_and_scrolls_short_windows() {
        let (left, top, width, _, scrolls) = menu_bounds(282., 340., 36., (8., 42.), 1000., 700.);
        assert_eq!((left, top, width, scrolls), (8., 42., 282., false));

        let (right_left, _, right_w, _, _) =
            menu_bounds(282., 180., 36., (f32::INFINITY, 42.), 1000., 700.);
        assert_eq!((right_left, right_w), (710., 282.));

        let (narrow_left, _, narrow_w, _, _) = menu_bounds(282., 200., 36., (120., 42.), 200., 600.);
        assert_eq!((narrow_left, narrow_w), (8., 184.));

        let (_, short_top, _, list_max_h, scrolls) =
            menu_bounds(282., 340., 36., (8., 42.), 800., 220.);
        assert!(scrolls);
        assert_eq!(short_top, 8.);
        assert_eq!(list_max_h, 192.);
    }

    #[test]
    fn print_shortcut_respects_disabled_document() {
        let (_dir, mut s) = sample_state(&["a.jpg"]);
        s.docs[0].loading = true;
        let mut tx = Tx::default();
        show_main(&mut s, &mut tx);
        assert!(on_key(&mut s, &Key::Command('p'), rune::Mods::default(), &mut tx));
        assert!(s.tab_menu.is_some());

        s.docs[0].loading = false;
        assert!(on_key(&mut s, &Key::Command('p'), rune::Mods::default(), &mut tx));
        assert!(s.tab_menu.is_none());
    }

    #[test]
    fn keyboard_navigation_handles_home_end_and_wrapping() {
        let (_dir, mut s) = sample_state(&["a.pdf", "b.pdf"]);
        let mut tx = Tx::default();
        show_main(&mut s, &mut tx);
        let list = s.tab_menu.as_ref().unwrap().items(&s);
        let valid = enabled_indices(&list);
        assert!(valid.len() >= 2);

        on_key(&mut s, &Key::End, rune::Mods::default(), &mut tx);
        assert_eq!(s.tab_menu.as_ref().unwrap().cursor, valid.last().copied());

        on_key(&mut s, &Key::Down, rune::Mods::default(), &mut tx);
        assert_eq!(s.tab_menu.as_ref().unwrap().cursor, valid.first().copied());

        on_key(&mut s, &Key::Up, rune::Mods::default(), &mut tx);
        assert_eq!(s.tab_menu.as_ref().unwrap().cursor, valid.last().copied());

        on_key(&mut s, &Key::Home, rune::Mods::default(), &mut tx);
        assert_eq!(s.tab_menu.as_ref().unwrap().cursor, valid.first().copied());
    }
}
