use super::*;

type Shortcuts = &'static [(&'static str, &'static str)];

const GENERAL: Shortcuts = &[
    ("Open files", "Ctrl O"),
    ("New Markdown note", "Ctrl N"),
    ("Open stream", "Ctrl U"),
    ("Close tab", "Ctrl W"),
    ("Reopen tab", "Ctrl Shift T"),
    ("Find file", "Ctrl K"),
    ("Next tab", "Ctrl Tab"),
    ("Move tab", "Ctrl Shift PgUp / PgDn"),
    ("Select tab", "Ctrl 1–9"),
    ("Fullscreen", "F11"),
    ("Change theme", "Ctrl L"),
];

fn section(t: &Theme, title: &str, rows: Shortcuts, width: f32, pitch: f32) -> El {
    let mut list = col().w(width);
    if !title.is_empty() {
        list = list.child(t.label(title, 12., 600., t.soft).h(22.));
    }
    for &(action, binding) in rows {
        let mut keys = row().center_y().gap(4.);
        for key in binding.split_whitespace() {
            if key == "/" {
                keys = keys.child(t.label("/", 12., 400., t.soft));
                continue;
            }
            let key = match key {
                "Ctrl" if cfg!(target_os = "macos") => "⌘",
                "Shift" if cfg!(target_os = "macos") => "⇧",
                "Alt" if cfg!(target_os = "macos") => "⌥",
                _ => key,
            };
            keys = keys.child(t.keycap(key, if pitch < 28. { 20. } else { 22. }, t.ink));
        }
        list = list.child(
            row()
                .w_full()
                .h(pitch)
                .center_y()
                .child(t.label(action, if pitch < 28. { 13. } else { 13.5 }, 400., t.muted))
                .child(el().grow(1.))
                .child(keys),
        );
    }
    list
}

pub(crate) fn dialog(s: &State, t: &Theme, w: f32, h: f32) -> El {
    let (title, rows): (&str, Shortcuts) = match s.doc().map(Doc::kind) {
        Some(Kind::Pdf) => (
            "PDF",
            &[
                ("Find text", "Ctrl F"),
                ("Next match", "F3"),
                ("Previous match", "Shift F3"),
                ("Go to page", "Ctrl G"),
                ("Change page", "← / →"),
                ("First or last page", "Home / End"),
                ("Zoom", "− / +"),
                ("Fit width", "0"),
                ("Fit page", "1"),
                ("Rotate right", "R"),
                ("Rotate left", "Shift R"),
                ("Page down / up", "Space / Shift Space"),
                ("Reflow text", "T"),
                ("Print", "Ctrl P"),
            ],
        ),
        Some(Kind::Video | Kind::Audio) => (
            "Playback",
            &[
                ("Play or pause", "Space"),
                ("Seek 5 seconds", "← / →"),
                ("Restart", "Home"),
                ("Volume", "↓ / ↑"),
                ("Mute", "M"),
                ("Jump to percentage", "0–9"),
                ("Playback speed", "[ / ]"),
                ("Reset speed", "Backspace"),
                ("Repeat", "L"),
                ("Set or clear loop", "Shift L"),
                ("Cycle audio track", "#"),
            ],
        ),
        Some(Kind::Image) => (
            "Image",
            &[
                ("Zoom in", "+"),
                ("Zoom out", "−"),
                ("Fit image", "0"),
                ("Actual size", "1"),
                ("Inspect / fit", "Double-click"),
                ("Rotate right", "R"),
                ("Rotate left", "Shift R"),
                ("Fullscreen", "F"),
                ("Transparency backdrop", "B"),
                ("Fine pan", "Shift Drag"),
                ("Continuous zoom", "Drag %"),
                ("Previous / next image", "PgUp / PgDn"),
                ("Pan", "← / ↑ / ↓ / →"),
                ("Print", "Ctrl P"),
            ],
        ),
        Some(Kind::Text) => (
            "Text",
            &[
                ("Save", "Ctrl S"),
                ("Save as", "Ctrl Shift S"),
                ("Version history", "Ctrl Shift H"),
                ("Markdown preview", "Ctrl Shift P"),
                ("Slash commands", "/"),
                ("Toggle file tree", "Ctrl Shift E"),
                ("Undo", "Ctrl Z"),
                ("Redo", "Ctrl Shift Z"),
                ("Bold", "Ctrl B"),
                ("Italic", "Ctrl I"),
                ("Underline", "Ctrl U"),
                ("Find text", "Ctrl F"),
                ("Next match", "F3"),
                ("Previous match", "Shift F3"),
                ("Go to line", "Ctrl G"),
                ("Text zoom", "Ctrl − / +"),
                ("Reset text zoom", "Ctrl 0"),
                ("Indent / dedent", "Tab / Shift Tab"),
                ("Print", "Ctrl P"),
            ],
        ),
        Some(Kind::Archive) => (
            "Archive",
            &[
                ("Open folder or file", "Enter"),
                ("Parent folder", "Backspace"),
                ("Back / Forward", "Alt ← / →"),
                ("Edit address bar", "Alt D"),
                ("Move selection", "↑ / ↓"),
                ("Toggle info pane", "Space"),
                ("Search & filter", "Ctrl F"),
                ("Select all", "Ctrl A"),
                ("Clear selection", "Esc"),
                ("Extract", "Ctrl E"),
                ("Copy text / path", "Ctrl C"),
                ("Copy path", "Ctrl Shift C"),
                ("Rename entry", "F2"),
                ("New folder", "Ctrl Shift N"),
                ("Test integrity", "T"),
                ("Delete selected", "Del"),
                ("Toggle flat list", "L"),
            ],
        ),
        None => ("", &[]),
    };
    let (extra_title, extra): (&str, Shortcuts) = match s.doc().map(Doc::kind) {
        Some(Kind::Video) => (
            "Video",
            &[
                ("Change chapter", "PgUp / PgDn"),
                ("Step one frame", ", / ."),
                ("Cycle subtitles", "J"),
                ("Toggle subtitles", "V"),
                ("Subtitle timing", "Z / X"),
                ("Episodes", "E"),
                ("Previous or next", "P / N"),
            ],
        ),
        Some(Kind::Audio) => (
            "Audio",
            &[
                ("Previous or next", "P / N"),
                ("Shuffle", "S"),
                ("Waveform", "W"),
                ("Queue", "Q"),
            ],
        ),
        Some(Kind::Pdf) => (
            "Annotate",
            &[
                ("Annotate bar", "A"),
                ("Select tool", "V"),
                ("Pen tool", "P"),
                ("Highlight / Brush", "H"),
                ("Underline selection", "U"),
                ("Strike selection", "X"),
                ("Eraser tool", "E"),
                ("Brush size", "[ / ]"),
                ("Cycle color", "C"),
                ("Undo / Redo", "Ctrl Z / Ctrl Shift Z"),
                ("Save annotations", "Ctrl S"),
                ("Delete selected", "Del"),
            ],
        ),
        _ => ("", &[]),
    };
    let wide = rows.len() >= 6;
    let width = if wide { (w - 40.).min(684.) } else { 388. };
    let inside = width - 52.;
    let column = if wide { (inside - 36.) * 0.5 } else { inside };
    // Size to the taller column including the section headings. Keep all
    // shortcuts within reach even in the smallest supported window.
    let (count, headings) = if wide {
        (
            rows.len().max(GENERAL.len() + extra.len()),
            if extra.is_empty() { 23. } else { 56. },
        )
    } else {
        (
            GENERAL.len() + rows.len(),
            if rows.is_empty() { 0. } else { 33. },
        )
    };
    let pitch = ((h - 114. - headings) / count as f32)
        .clamp(24., 34.)
        .floor();
    let general = section(t, if wide { "General" } else { "" }, GENERAL, column, pitch);
    let context = section(t, title, rows, column, pitch);
    let content = if wide {
        let mut left = col().gap(10.).child(general);
        if !extra.is_empty() {
            left = left.child(section(t, extra_title, extra, column, pitch));
        }
        row().w(inside).gap(36.).child(left).child(context)
    } else if rows.is_empty() {
        general
    } else {
        col().gap(10.).child(general).child(context)
    };
    let panel = col()
        .key("shortcut-panel")
        .modal(true, |s: &mut State| s.shortcuts = false)
        .label("Keyboard shortcuts")
        .shadow(16., 40., color("#00000058"))
        .w(width)
        .px(24.)
        .py(20.)
        .radius(16.)
        .fill(t.stage)
        .border(1., t.edge)
        .child(
            row()
                .w_full()
                .center_y()
                .child(t.label("Keyboard shortcuts", 17., 600., t.ink))
                .child(el().grow(1.))
                .child(
                    t.icon_btn("close-help", "Close (Esc)", &s.icons.x, false)
                        .size(28., 28.)
                        .on_press(|s: &mut State| s.shortcuts = false),
                ),
        )
        .child(el().h(12.))
        .child(
            col()
                .key("key-list")
                .w_full()
                .px(2.)
                .max_h(h - 114.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(content),
        );
    col()
        .key("shortcuts")
        .transition(rune::Transition::opacity())
        .transition_motion(ease(0.13), ease(0.1))
        .absolute(0., 0.)
        .size(w, h)
        .center()
        .fill(color(if t.light { "#12131c66" } else { "#04050ab8" }))
        .child(panel)
}
