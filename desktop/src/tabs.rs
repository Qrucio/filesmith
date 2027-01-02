use super::*;
mod closed;
pub(crate) use closed::Closed;
mod labels;
pub(super) use labels::Labels;
pub(crate) mod menu;
pub(crate) mod switcher;
pub const HEIGHT: f32 = 40.;
const GAP: f32 = 4.;
const INSET: f32 = 8.;
const BUTTON: f32 = 32.;

#[derive(Clone, Copy)]
struct TabDrag(u64);

fn file_icon(icons: &Icons, kind: Kind) -> &Pixels {
    match kind {
        Kind::Pdf | Kind::Text => &icons.file_text,
        Kind::Video => &icons.film,
        Kind::Audio => &icons.audio_lines,
        Kind::Image => &icons.image,
        Kind::Archive => &icons.archive,
    }
}

// Keep hit targets stationary when switching. Size to the filename once,
// then share any available space evenly between the longer titles.
fn tab_widths(natural: &mut [f32], available: f32) {
    if natural.is_empty() {
        return;
    }
    let space = available - GAP * (natural.len() as f32 - 1.);
    const MIN_WIDTH: f32 = 120.;
    // Once the strip must scroll anyway, leave enough space for ordinary
    // filenames instead of squeezing every tab down to its minimum.
    if natural.iter().map(|w| w.min(MIN_WIDTH)).sum::<f32>() > space {
        for width in natural {
            *width = width.min(192.);
        }
        return;
    }
    let mut limit = (space / natural.len() as f32).floor().max(MIN_WIDTH);
    // Small names can leave extra room for longer ones. A second pass is
    // enough to redistribute that space without sorting on every frame.
    let spare: f32 = natural.iter().map(|width| (limit - width).max(0.)).sum();
    let long = natural.iter().filter(|w| **w > limit).count();
    if long != 0 && limit > MIN_WIDTH {
        limit += (spare / long as f32).floor();
    }
    for width in natural {
        *width = width.min(limit);
    }
}

pub fn bar(s: &State, t: &Theme, w: f32) -> El {
    let mut strip = row()
        .key("tabs")
        .size(w, HEIGHT)
        .px(INSET)
        .center_y()
        .gap(GAP)
        .fill(t.bg)
        .border_sides([0., 0., 1., 0.], t.line)
        .on_secondary_press(|s: &mut State, press, tx| {
            menu::open(s, None, press, tx);
        })
        .child(
            t.icon_btn(
                "main-menu",
                "Main menu",
                &s.icons.menu,
                s.tab_menu.as_ref().is_some_and(menu::TabMenu::is_main),
            )
            .size(BUTTON, BUTTON)
            .on_press(menu::show_main),
        );
    if !s.docs.is_empty() {
        let available = w - 2. * INSET - 3. * GAP - 2. * BUTTON;
        let (tabs, overflow) = file_tabs(s, t, available);
        strip = strip.child(tabs);
        if overflow {
            strip = strip.child(
                t.icon_btn("switch-files", "Find tab (Ctrl+K)", &s.icons.search, false)
                    .size(BUTTON, BUTTON)
                    .on_press(switcher::show),
            );
        }
    }
    strip.child(el().grow(1.)).child(
        t.icon_btn(
            "open-files",
            "Open files, streams or a new note",
            &s.icons.plus,
            s.tab_menu.as_ref().is_some_and(menu::TabMenu::is_open),
        )
        .size(BUTTON, BUTTON)
        .on_press(menu::show_open),
    )
}

fn file_tabs(s: &State, t: &Theme, available: f32) -> (El, bool) {
    let mut widths: Vec<_> = s
        .docs
        .iter()
        .map(|d| {
            *d.tab_width.get_or_init(|| {
                let (width, _) =
                    rune::text::measure(&d.source_name(), &[], ui::sans(13., 600.), None);
                (width.ceil() + 66.).clamp(140., 240.)
            })
        })
        .collect();
    // Give related chapters and episodes space for their distinguishing
    // caption, rather than reserving room for the full shared filename.
    let gaps = GAP * (widths.len() as f32 - 1.);
    let crowded = widths.iter().sum::<f32>() + gaps > available;
    let show_icons = !crowded || s.docs.iter().any(|d| d.kind() != s.docs[0].kind());
    let labels = s.labels();
    for (doc, width) in s.docs.iter().zip(&mut widths) {
        if let Some(short) = labels.compact_width(doc, crowded) {
            *width = (short + if show_icons { 66. } else { 48. }).clamp(112., 240.);
        } else if !show_icons {
            *width -= 18.;
        }
    }
    tab_widths(&mut widths, available);
    let total = widths.iter().sum::<f32>() + gaps;
    let overflow = total > available;
    let available = if overflow {
        available - BUTTON - GAP
    } else {
        available
    };
    let mut tabs = row()
        .key("file-tabs")
        .role("tablist")
        .label("Open files")
        .w(total.min(available))
        .center_y()
        .gap(GAP)
        .scroll_x()
        .scroll_x_wheel(true)
        .scroll_edge_fade(9.)
        .scroll_margin(8.)
        .on_layout_tx(move |s: &mut State, _, tx| {
            // Resizing or restoring a session can put the active tab outside
            // the scroll viewport without a tab selection event.
            if overflow && let Some(doc) = s.doc() {
                tx.scroll_into_view(format!("tab-{}", doc.id));
            }
            tx.live_only();
        });
    for (i, d) in s.docs.iter().enumerate() {
        let width = widths[i];
        let narrow = show_icons && width < 140.;
        let id = d.id;
        let selected = s.active == Some(i);
        let menu_target = s.tab_menu.as_ref().is_some_and(|m| m.target() == Some(id));
        let name = d.source_name();
        let ic = file_icon(&s.icons, d.kind());
        let ink = if selected { t.ink } else { t.muted };
        let mut tab = row()
            .key(format!("tab-{}", d.id))
            .role("tab")
            .checked(selected)
            .focusable(true)
            .label(name.clone())
            .help(
                d.path
                    .as_deref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone()),
            )
            .help_delay(0.6)
            .size(width, 30.)
            .pl(if show_icons { 8. } else { 12. })
            .pr(if narrow { 3. } else { 5. })
            .gap(if narrow { 4. } else { 6. })
            .hover_group()
            .center_y()
            .radius(7.)
            .cursor(Cursor::Pointer)
            .fill(if selected {
                t.active_bg
            } else if menu_target {
                t.hover
            } else {
                Color::TRANSPARENT
            })
            .hover(if selected { t.active_bg } else { t.hover })
            .drag_payload(TabDrag(id))
            .drag_preview_label(name.clone())
            .on_payload_hover(move |s: &mut State, hover, tx| {
                let target = hover.point().and_then(|p| {
                    let dragged = hover.downcast_ref::<TabDrag>()?.0;
                    let from = s.docs.iter().position(|d| d.id == dragged)?;
                    let after = p.x > width * 0.5 || (p.x == width * 0.5 && from < i);
                    let slot = i + usize::from(after);
                    (slot != from && slot != from + 1).then_some((id, after))
                });
                if s.tab_drop == target {
                    tx.live_only()
                } else {
                    s.tab_drop = target;
                }
            })
            .on_payload_drop_as(move |s: &mut State, dragged: &TabDrag, point, tx| {
                let Some(from) = s.docs.iter().position(|d| d.id == dragged.0) else {
                    return;
                };
                let after = point.x > width * 0.5 || (point.x == width * 0.5 && from < i);
                let slot = i + usize::from(after);
                s.move_tab(from, slot - usize::from(slot > from));
                s.tab_drop = None;
                tx.scroll_into_view(format!("tab-{}", dragged.0));
            })
            .on_middle_press(move |s: &mut State, tx: &mut Tx| {
                s.close_tab(i);
                s.reveal(tx);
            })
            .on_secondary_press(move |s: &mut State, press, tx| {
                menu::open(s, Some(id), press, tx);
            })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.select_tab(i);
                s.reveal(tx);
            });
        if !show_icons && i > 0 && !selected && s.active != Some(i - 1) {
            tab = tab.child(
                el().key("divider")
                    .absolute(0., 8.)
                    .size(1., 14.)
                    .fill(t.edge),
            );
        }
        if show_icons {
            tab = tab.child(t.icon(
                ic,
                if narrow { 14. } else { 16. },
                if selected { t.muted } else { t.soft },
            ));
        }
        tab = tab.child(
            t.label(
                labels.caption(d, crowded, narrow, name),
                13.,
                if selected { 600. } else { 500. },
                ink,
            )
            .grow(1.)
            .truncate_middle(),
        );
        // The unsaved dot shares the close slot, so edits never reflow the title.
        let dirty = d.dirty();
        let mut close = row()
            .key(format!("close-{id}"))
            .label(if dirty {
                "Close file with unsaved changes"
            } else {
                "Close file"
            })
            .role("button")
            .help("Close file (Ctrl+W)")
            .size(22., 22.)
            .press_scale(0.92)
            .center()
            .radius(5.)
            .hover(color(if t.light { "#0f111a14" } else { "#ffffff1a" }))
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.close_tab(i);
                s.reveal(tx);
            })
            .child(
                t.icon(&s.icons.x, 13., t.muted)
                    .group_opacity(if selected && !dirty { 0.72 } else { 0. }, 1.),
            );
        if dirty {
            close = close.child(
                el().key("unsaved")
                    .size(6., 6.)
                    .transition(rune::Transition::scale(0.6).combined(rune::Transition::opacity()))
                    .transition_motion(ui::ease(0.13), ui::ease(0.09))
                    .absolute(8., 8.)
                    .radius(3.)
                    .fill(t.accent)
                    .group_opacity(1., 0.),
            );
        }
        tab = tab.child(close);
        if let Some((target, after)) = s.tab_drop
            && target == id
        {
            tab = tab.child(
                el().key("insertion")
                    .absolute(if after { width } else { -2. }, 3.)
                    .size(2., 24.)
                    .radius(1.)
                    .fill(t.accent),
            );
        }
        tabs = tabs.child(tab);
    }
    (tabs, overflow)
}

impl State {
    // Only rearrange the existing documents. Selection by identity keeps the
    // current decoder, PDF worker and viewport alive across a reorder.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.docs.len() || to >= self.docs.len() {
            return;
        }
        self.tab_menu = None;
        let active = self.doc().map(|d| d.id);
        if from < to {
            self.docs[from..=to].rotate_left(1)
        } else {
            self.docs[to..=from].rotate_right(1)
        }
        self.active = active.and_then(|id| self.docs.iter().position(|d| d.id == id));
    }
    fn close_matching(&mut self, fallback_id: u64, should_close: impl Fn(usize) -> bool) {
        let remove = self
            .docs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| should_close(i).then_some(d.id))
            .collect();
        if !close_guard::defer(
            self,
            close_guard::Request::Group {
                keep: fallback_id,
                remove,
            },
        ) {
            self.close_matching_now(fallback_id, should_close);
        }
    }
    pub(crate) fn close_matching_now(
        &mut self,
        fallback_id: u64,
        should_close: impl Fn(usize) -> bool,
    ) {
        let active_id = self.doc().map(|d| d.id);
        let active_closed = self.active.is_some_and(&should_close);
        if !self.docs.iter().enumerate().any(|(i, _)| should_close(i)) {
            return;
        }
        self.tab_menu = None;
        if active_closed {
            self.leave_tab();
        }
        let mut kept = Vec::with_capacity(self.docs.len());
        let mut removed = Vec::new();
        for (i, d) in self.docs.drain(..).enumerate() {
            if should_close(i) {
                removed.push((i, d));
            } else {
                kept.push(d);
            }
        }
        self.docs = kept;
        self.tab_labels.take();
        self.tab_drop = None;
        self.feedback = None;
        let batch = removed[0].1.id;
        let prior = self.closed.len();
        for (i, closed) in removed.into_iter().rev() {
            self.remember_closed(i, &closed, batch);
        }
        let count = self.closed.len() - prior;
        if count > 1 {
            self.feedback = Some(feedback::Feedback::group(count));
        }
        self.trim_closed();
        if self.docs.iter().filter(|d| d.kind() == Kind::Audio).count() < 2 {
            self.audio_tabs = false;
        }
        if active_closed {
            self.active = None;
            let next = self
                .docs
                .iter()
                .position(|d| d.id == fallback_id)
                .unwrap_or(0);
            if !self.docs.is_empty() {
                self.select_tab(next);
            }
        } else {
            self.active = active_id.and_then(|id| self.docs.iter().position(|d| d.id == id));
            self.scan_folder();
        }
    }
    pub(super) fn close_other_tabs(&mut self, id: u64) {
        let Some(idx) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        self.close_matching(id, |i| i != idx);
    }
    pub(super) fn close_tabs_right(&mut self, id: u64) {
        let Some(idx) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        self.close_matching(id, |i| i > idx);
    }
    pub(super) fn close_tabs_left(&mut self, id: u64) {
        let Some(idx) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        self.close_matching(id, |i| i < idx);
    }
    pub(super) fn duplicate_tab(&mut self, id: u64) {
        let Some(idx) = self.docs.iter().position(|d| d.id == id) else {
            return;
        };
        let src = &self.docs[idx];
        if src.video.remote() {
            return;
        }
        let Some(path) = src.path.clone() else {
            return;
        };
        let kind = src.kind();
        let Some(tab) = session::Tab::capture(src) else {
            return;
        };
        if !path.is_file() {
            self.message = format!("Could not find {}", path.display());
            return;
        }
        let new_id = self.next_id;
        self.next_id += 1;
        let mut doc = Self::make_doc(new_id, Some(path.clone()), file_stem_of(&path), kind);
        tab.resume(&mut doc);
        if kind == Kind::Audio {
            self.audio_tabs = true;
        }
        let insert = idx + 1;
        self.docs.insert(insert, doc);
        if let Some(active) = self.active.as_mut().filter(|i| **i >= insert) {
            *active += 1;
        }
        self.tab_labels.take();
        self.tab_drop = None;
        self.select_tab(insert);
    }
    pub(crate) fn focus_document(&self, tx: &mut Tx) {
        if self.pending_close.is_some() || self.stream_form.is_some() {
            return;
        }
        if let Some(d) = self.doc().filter(|d| !d.loading) {
            if d.find_open {
                tx.focus(
                    if d.kind() == Kind::Pdf {
                        "pdf-find-input"
                    } else {
                        "find-input"
                    },
                    false,
                );
            } else if d.body.is_some() {
                let preview = d
                    .text_meta
                    .as_ref()
                    .is_some_and(|m| m.history_preview.is_some());
                let prefix = if preview { "doc-preview" } else { "doc-body" };
                tx.focus(format!("{prefix}-{}", d.id), false);
            }
        }
    }
    pub fn reveal(&mut self, tx: &mut Tx) {
        if let Some(d) = self.doc() {
            tx.scroll_into_view(format!("tab-{}", d.id));
        }
        self.focus_document(tx);
        if self.pending_close.is_some() {
            tx.animated();
        } else {
            self.player.show_controls(tx);
            tx.instant();
            feedback::arm(self, tx);
        }
    }
    pub fn tab_key(&mut self, key: &Key, mods: rune::Mods, tx: &mut Tx) -> bool {
        let Some(index) = self.active else {
            return false;
        };
        let n = self.docs.len();
        match key {
            Key::Tab if mods.ctrl || mods.cmd => {
                self.select_tab((index + if mods.shift { n - 1 } else { 1 }) % n)
            }
            Key::PageUp | Key::PageDown if n > 1 && (mods.ctrl || mods.cmd) => {
                let next = if matches!(key, Key::PageUp) {
                    (index + n - 1) % n
                } else {
                    (index + 1) % n
                };
                if mods.shift {
                    self.move_tab(index, next);
                    tx.scroll_into_view(format!("tab-{}", self.docs[next].id));
                    return true;
                }
                self.select_tab(next);
            }
            Key::Command('w') => self.close_tab(index),
            Key::Command(c @ '1'..='9') if n > 1 => self.select_tab(if *c == '9' {
                n - 1
            } else {
                *c as usize - '1' as usize
            }),
            _ => return false,
        }
        self.reveal(tx);
        true
    }
}
// Only update the shell title when the active file changes, never per video frame.
pub(super) fn window_title(s: &State) -> El {
    el().key(format!(
        "title-{:?}",
        s.doc().map(|d| (
            d.id,
            d.dirty(),
            if d.kind() == Kind::Text {
                d.path.as_deref().and_then(|p| p.file_name())
            } else {
                None
            }
        ))
    ))
    .absolute(0., 0.)
    .size(0., 0.)
    .on_mount(|s: &mut State, tx| {
        tx.set_title(s.doc().map_or_else(
            || "FileSmith".to_owned(),
            |d| {
                format!(
                    "{}{} — FileSmith",
                    if d.dirty() { "• " } else { "" },
                    d.source_name()
                )
            },
        ));
        tx.live_only();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windowed_bar_keeps_one_pair_of_controls_at_every_tab_count() {
        for count in [0, 1, 2, 12] {
            let mut s = State::empty();
            for id in 1..=count {
                s.docs.push(State::make_doc(
                    id,
                    None,
                    format!("image-{id}.jpg"),
                    Kind::Image,
                ));
            }
            s.active = (count > 0).then_some(0);
            let mut rt = rune::Runtime::new(s, view, (680., 460.), rune::Env::default());
            rt.frame(0.);
            let elements = rt.elements();
            let rects = |key: &str| {
                elements
                    .iter()
                    .filter(|el| el.key.as_deref() == Some(key))
                    .map(|el| el.rect)
                    .collect::<Vec<_>>()
            };
            assert_eq!(rects("tabs"), [[0., 0., 680., HEIGHT]]);
            assert_eq!(rects("main-menu").len(), 1);
            assert_eq!(rects("main-menu")[0][0], INSET);
            assert_eq!(rects("open-files").len(), 1);
            assert_eq!(rects("open-files")[0][0], 680. - INSET - BUTTON);
            assert_eq!(rects("tab-1").len(), usize::from(count > 0));
            assert_eq!(rects("switch-files").len(), usize::from(count == 12));
            rt.set_full_screen(true);
            rt.frame(1. / 60.);
            // Rune retains exiting elements until their transitions finish.
            assert!(
                !rt.elements()
                    .iter()
                    .any(|el| !el.exiting && el.key.as_deref() == Some("tabs"))
            );
        }
    }

    #[test]
    fn moving_tabs_preserves_selection_and_decoder_generation() {
        let temp = tempfile::tempdir().unwrap();
        let files = ["first.mp4", "second.pdf", "third.jpg"].map(|name| temp.path().join(name));
        for f in &files {
            std::fs::write(f, b"").unwrap();
        }
        let mut s = State::new();
        s.open_external(&files);
        let generation = s.generation;
        let id = s.doc().unwrap().id;
        for (from, to, expected) in [(0, 2, 2), (1, 0, 2), (2, 1, 1), (0, 2, 0)] {
            s.move_tab(from, to);
            assert_eq!(s.active, Some(expected));
            assert_eq!(s.doc().unwrap().id, id);
            assert_eq!(s.generation, generation);
        }
    }
    #[test]
    fn tabs_share_available_space_and_scroll_when_crowded() {
        let mut widths = [140., 240., 240.];
        tab_widths(&mut widths, 548.);
        assert_eq!(widths, [140., 200., 200.]);
        tab_widths(&mut widths, 300.);
        assert_eq!(widths, [140., 192., 192.]);
    }
    #[test]
    fn seven_mixed_tabs_fit_a_medium_window_without_overflow() {
        let mut widths = [150., 152., 151., 158., 170., 160., 140.];
        tab_widths(&mut widths, 864.);
        assert_eq!(widths, [120.; 7]);
    }

    #[test]
    fn reopening_restores_index_and_position_without_retaining_documents() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["a.jpg", "b.pdf", "c.mp4"].map(|name| dir.path().join(name));
        for f in &files {
            std::fs::write(f, b"").unwrap();
        }
        let mut s = State::new();
        s.open_external(&files);
        s.docs[1].pdf_resume = Some((6, 0.35));
        s.docs[2].time = 12.5;
        s.select_tab(2);
        s.close_tab(1);
        s.reopen_tab();
        assert_eq!(s.active, Some(1));
        assert_eq!(s.doc().unwrap().pdf_resume, Some((6, 0.35)));
        assert_eq!(s.docs[2].time, 12.5);
        s.close_tab(2);
        s.close_tab(1);
        s.close_tab(0);
        for _ in 0..3 {
            s.reopen_tab();
        }
        assert_eq!(
            s.docs.iter().map(Doc::source_name).collect::<Vec<_>>(),
            ["a.jpg", "b.pdf", "c.mp4"]
        );
        assert_eq!(s.doc().unwrap().time, 0.);
        assert_eq!(s.doc().unwrap().video.resume_at, Some(12.5));
        assert!(s.closed.is_empty());
    }
    #[test]
    fn reopening_missing_file_keeps_active_tab_and_earlier_history() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["a.jpg", "b.pdf", "c.txt"].map(|name| dir.path().join(name));
        for f in &files {
            std::fs::write(f, b"").unwrap();
        }
        let mut s = State::new();
        s.open_external(&files);
        s.close_tab(2);
        s.close_tab(1);
        std::fs::remove_file(&files[1]).unwrap();
        s.reopen_tab();
        assert_eq!(s.doc().unwrap().source_name(), "a.jpg");
        assert!(s.message.contains("b.pdf"));
        s.reopen_tab();
        assert_eq!(s.doc().unwrap().source_name(), "c.txt");
        assert!(s.message.is_empty());
    }

    #[test]
    fn launcher_and_later_requests_share_one_ordered_tab_list() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a #1.pdf", "b.mp4", "c.flac", "d.jpg"] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        let mut s = State::new();
        let files =
            |args: &[&str]| launch_files(args.iter().map(std::ffi::OsString::from), dir.path()).0;
        s.open_external(&files(&["--files", "a #1.pdf", "b.mp4", "c.flac"]));
        assert_eq!(s.active, Some(0));
        assert_eq!(s.docs.len(), 3);
        s.open_external(&files(&["--files", "b.mp4", "d.jpg", "d.jpg"]));
        assert_eq!(s.active, Some(1));
        assert_eq!(
            s.docs.iter().map(Doc::source_name).collect::<Vec<_>>(),
            ["a #1.pdf", "b.mp4", "c.flac", "d.jpg"]
        );
        s.close_tab(0);
        assert_eq!(s.doc().unwrap().kind(), Kind::Video);
        s.close_tab(0);
        assert_eq!(s.doc().unwrap().kind(), Kind::Audio);
    }
}
