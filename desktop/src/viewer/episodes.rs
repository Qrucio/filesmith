use super::*;

pub(super) fn toggle(s: &mut State, tx: &mut Tx) {
    s.player.tracks_open = false;
    s.player.episodes_open = !s.player.episodes_open;
    s.player.show_controls(tx);
    tx.animated();
}

pub(super) fn header(s: &State, d: &Doc, t: &Theme) -> El {
    let video = &d.video;
    let count = format!("{} / {}", video.current + 1, video.items.len());
    let width = (count.len() as f32 * 8. + 47.).max(84.);
    hold_controls(row().key("video-header"))
        .size(width, 32.)
        .absolute(16., 14.)
        .radius(9.)
        .fill(color("#111216cc"))
        .transition(rune::Transition::opacity())
        .transition_motion(ease(0.12), ease(0.12))
        .child(
            button("episodes", "Episodes (E)")
                .size(width, 32.)
                .radius(9.)
                .gap(8.)
                .checked(s.player.episodes_open)
                .on_press(toggle)
                .child(t.icon(&s.icons.queue, 17., t.ink))
                .child(t.number(count, t.ink)),
        )
}

pub(super) fn panel(s: &State, d: &Doc, t: &Theme, w: f32, h: f32) -> El {
    let v = &d.video;
    let width = (w * 0.41).clamp(352., 456.).round();
    let rows = v.items.len();
    let reserve = TRANSPORT_HEIGHT + overlay_margin(h) + 8.;
    let shown = ((h - 176. - reserve) / 44.)
        .floor()
        .min(rows as f32)
        .max(1.);
    let selected = format!("episode-{}", v.current);
    let title = if v.torrent.is_some() {
        "Torrent files"
    } else {
        "Episodes"
    };
    let theme = Theme::new(false, w);
    let list = col()
        .key("episode-list")
        .size(width - 24., shown * 44.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.)
        .child(
            col()
                .key("episode-items")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    rows,
                    44.,
                    |_: &State, i| format!("episode-{i}").into(),
                    move |s: &State, i| {
                        let Some(v) = s.doc().map(|d| &d.video) else {
                            return el();
                        };
                        let Some(item) = v.items.get(i) else {
                            return el();
                        };
                        let current = i == v.current;
                        let name = item.label.clone();
                        let size_text = (item.size > 0).then(|| engine::format_bytes(item.size));
                        let label_w = if size_text.is_some() {
                            (width - 96. - 78.).max(80.)
                        } else {
                            width - 96.
                        };
                        let mut line = row()
                            .size(width - 24., 44.)
                            .px(10.)
                            .center_y()
                            .gap(10.)
                            .radius(7.)
                            .role("button")
                            .focusable(true)
                            .label(name.clone())
                            .help(item.path.to_string_lossy().as_ref())
                            .cursor(Cursor::Pointer)
                            .checked(current)
                            .fill(if current {
                                color("#ffffff1d")
                            } else {
                                Color::TRANSPARENT
                            })
                            .hover(color("#ffffff14"))
                            .press(color("#ffffff24"))
                            .child(row().size(28., 30.).center().child(if current {
                                theme.icon(&s.icons.audio_lines, 16., theme.ink)
                            } else {
                                theme.number(format!("{:02}", i + 1), theme.soft)
                            }))
                            .child(
                                theme
                                    .label(
                                        name,
                                        14.,
                                        if current { 600. } else { 400. },
                                        if current { theme.ink } else { theme.muted },
                                    )
                                    .w(label_w)
                                    .truncate_middle(),
                            )
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                s.episode_at(i);
                                s.reveal(tx);
                            });
                        if let Some(sz) = size_text {
                            line = line.child(
                                row()
                                    .w(68.)
                                    .center_y()
                                    .child(el().grow(1.))
                                    .child(theme.number(sz, theme.soft)),
                            );
                        }
                        line
                    },
                )
                .reveal_selected(true)
                .virtual_selected_row(Some(&selected)),
        );
    let next = v.current + 1 < v.items.len();
    let mut actions = row()
        .w_full()
        .h(40.)
        .center_y()
        .gap(6.)
        .child(
            row()
                .key("episode-auto")
                .role("button")
                .focusable(true)
                .checked(v.auto)
                .label("Play next automatically")
                .h(34.)
                .radius(7.)
                .hover(t.hover)
                .pr(10.)
                .gap(9.)
                .pl(10.)
                .center_y()
                .cursor(Cursor::Pointer)
                .child(
                    row()
                        .size(30., 18.)
                        .radius(9.)
                        .fill(if v.auto { t.ink } else { color("#ffffff40") })
                        .child(
                            el().size(14., 14.)
                                .radius(7.)
                                .animated_changes()
                                .absolute(2., 2.)
                                .offset(if v.auto { 12. } else { 0. }, 0.)
                                .offset_motion(ease(0.14))
                                .fill(if v.auto { t.stage } else { t.ink }),
                        ),
                )
                .child(t.label("Auto-play next", 13., 500., t.muted))
                .on_press(|s: &mut State| {
                    if let Some(d) = s.doc_mut() {
                        d.video.auto = !d.video.auto;
                    }
                }),
        )
        .child(el().grow(1.));
    if v.current > 0 {
        actions = actions.child(
            t.icon_btn("episode-prev", "Previous (P)", &s.icons.chevron_left, false)
                .on_press(|s: &mut State| {
                    s.episode_by(-1);
                }),
        );
    }
    if next {
        actions = actions.child(
            t.icon_btn("episode-next", "Next (N)", &s.icons.chevron_right, false)
                .on_press(|s: &mut State| {
                    s.episode_by(1);
                }),
        );
    }
    el().key("episode-overlay")
        .size(w, h)
        .absolute(0., 0.)
        .child(
            floating(col().key("episode-panel"))
                .modal(true, |s: &mut State| s.player.episodes_open = false)
                .label(title)
                .focus_return("episodes")
                .w(width)
                .absolute(16., 56.)
                .padding(12.)
                .gap(5.)
                .radius(14.)
                .fill(color("#131419fa"))
                .border(1., color("#ffffff20"))
                .shadow(10., 26., color("#00000055"))
                .child(
                    row()
                        .w_full()
                        .h(36.)
                        .center_y()
                        .pl(10.)
                        .gap(9.)
                        .child(t.label(title, 17., 600., t.ink))
                        .child(t.number(rows.to_string(), t.soft))
                        .child(el().grow(1.))
                        .child(
                            t.icon_btn("episode-close", "Dismiss (Esc)", &s.icons.x, false)
                                .on_press(toggle),
                        ),
                )
                .child(list)
                .child(el().w_full().h(1.).fill(t.line))
                .child(actions),
        )
}
