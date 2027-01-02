use super::*;

pub(super) fn song_time(seconds: f64) -> String {
    if seconds >= 3600. {
        return clock(seconds);
    }
    let seconds = seconds.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl State {
    pub fn prev_song(&mut self, tx: &mut Tx) -> bool {
        if self.queue().len() <= 1 {
            return false;
        }
        if self.doc().is_some_and(|d| d.time > 3.0) {
            self.command("seek 0 absolute+exact");
            self.player.flash(Readout::Seek, tx);
            return true;
        }
        self.step_song(false, true, tx)
    }
}

// A single record already has a prominent sleeve and artist credit. Show
// track numbers in that case and reserve repeated artwork for mixed queues.
fn same_record(s: &State, order: &[usize]) -> (bool, bool) {
    // Bound the check on every playback tick, even in a library-sized folder.
    if !(2..=128).contains(&order.len()) {
        return (false, false);
    }
    let folder = s.folder_queue();
    let song = |i: usize| {
        if let Some(folder) = folder {
            folder.tracks.get(i).map(|track| &track.song)
        } else {
            s.docs.get(i).and_then(|d| d.song.as_ref())
        }
    };
    let Some(first) = song(order[0]) else {
        return (false, false);
    };
    fn record_artist(s: &music::Song) -> &str {
        if s.album_artist.is_empty() {
            s.artist.as_str()
        } else {
            s.album_artist.as_str()
        }
    }
    let first_artist = record_artist(first);
    let same = !first.album.is_empty()
        && !first_artist.is_empty()
        && order[1..].iter().all(|&i| {
            song(i).is_some_and(|other| {
                other.album == first.album && record_artist(other) == first_artist
            })
        });
    if !same {
        return (false, false);
    }
    let first_disc = first.disc.unwrap_or(1);
    let multi_disc = order[1..]
        .iter()
        .any(|&i| song(i).is_some_and(|other| other.disc.unwrap_or(1) != first_disc));
    (true, multi_disc)
}

fn track_height(album: bool) -> f32 {
    if album { 44. } else { 58. }
}

fn track(
    s: &State,
    t: &Theme,
    index: usize,
    position: usize,
    w: f32,
    album: bool,
    multi_disc: bool,
) -> El {
    let Some(id) = s.queue_id(index) else {
        return el();
    };
    let active = s.queue_current() == Some(index);
    let playing = active && s.playing;
    let (song, title, duration) = if let Some(f) = s.folder_queue() {
        let track = &f.tracks[index];
        let song = if active {
            s.doc().and_then(|d| d.song.as_ref()).unwrap_or(&track.song)
        } else {
            &track.song
        };
        let title = if song.title.is_empty() {
            file_stem_of(&track.path)
        } else {
            song.title.clone()
        };
        (Some(song), title, song.duration)
    } else {
        let d = &s.docs[index];
        (
            d.song.as_ref(),
            d.song_title(),
            d.song
                .as_ref()
                .map_or(0., |s| s.duration)
                .max(d.data.duration()),
        )
    };
    let time_width = if duration >= 3600. { 66. } else { 40. };
    // Give text an explicit measure. A long title must never take space from
    // the duration column, even before Rune has measured the faded text.
    let pad = 10.;
    let gap = 10.;
    let art_size = if album && multi_disc {
        38.
    } else if album {
        26.
    } else {
        38.
    };
    let measure = (w - 2. * (pad + gap) - art_size - time_width).max(0.);
    let mut metadata = col().w(measure).gap(2.).child(
        t.label(title.clone(), 14., if active { 600. } else { 500. }, t.ink)
            .w(measure)
            .truncate_fade(),
    );
    let mut label = title;
    if let Some(song) = song {
        let credit = if song.artist.is_empty() {
            &song.album
        } else {
            &song.artist
        };
        if !credit.is_empty() {
            label.push_str(" — ");
            label.push_str(credit);
            if !album {
                metadata = metadata.child(
                    t.label(credit, 13., 400., color("#ffffffb8"))
                        .w(measure)
                        .truncate_fade(),
                );
            }
        }
    }
    let mut art = row()
        .size(art_size, art_size)
        .center()
        .radius(6.)
        .clip_rounded(6.);
    let thumb = song.filter(|_| !album).and_then(|song| {
        song.thumb.as_ref().or_else(|| {
            let current = s.doc()?.song.as_ref()?;
            if !song.album.is_empty()
                && song.album == current.album
                && song.album_artist == current.album_artist
            {
                current.thumb.as_ref()
            } else {
                None
            }
        })
    });
    if let Some(thumb) = thumb {
        art = art.pixels_fit(thumb, SurfaceFit::Fill);
        if playing {
            art = art.child(
                row()
                    .size(art_size, art_size)
                    .center()
                    .absolute(0., 0.)
                    .fill(color("#00000088"))
                    .group_opacity(1., 0.)
                    .group_motion(ease(0.09), ease(0.14))
                    .child(t.icon(&s.icons.audio_lines, 18., t.ink)),
            );
        }
    } else {
        art = art.child(
            (if playing {
                t.icon(&s.icons.audio_lines, 16., t.ink)
            } else {
                let n = song
                    .filter(|_| album)
                    .and_then(|song| song.track)
                    .map_or(position + 1, |n| n as usize);
                let text = if album && multi_disc {
                    let disc = song.and_then(|song| song.disc).unwrap_or(1);
                    format!("D{disc}·{n}")
                } else {
                    n.to_string()
                };
                t.number(text, if active { t.ink } else { color("#ffffffaa") })
            })
            .group_opacity(1., 0.)
            .group_motion(ease(0.09), ease(0.14)),
        );
    }
    let action = if playing {
        &s.icons.pause
    } else {
        &s.icons.play
    };
    let action_size = if album && !multi_disc { 16. } else { 20. };
    art = art.child(
        row()
            .size(art_size, art_size)
            .absolute(0., 0.)
            .center()
            .fill(if album {
                Color::TRANSPARENT
            } else {
                color("#00000070")
            })
            .group_opacity(0., 1.)
            .group_motion(ease(0.09), ease(0.14))
            .child(t.icon(action, action_size, color("#ffffff"))),
    );
    row()
        .size(w, track_height(album))
        .px(pad)
        .gap(gap)
        .center_y()
        .label(label.clone())
        .help(label)
        .help_delay(0.65)
        .role("button")
        .focusable(true)
        .checked(active)
        .cursor(Cursor::Pointer)
        .radius(10.)
        .hover_group()
        .fill(if active {
            color("#ffffff1c")
        } else {
            Color::TRANSPARENT
        })
        .hover(if active {
            color("#ffffff28")
        } else {
            color("#ffffff12")
        })
        .hover_motion(ease(0.09), ease(0.14))
        .press(color("#ffffff30"))
        .press_scale(0.991)
        .press_motion(ease(0.09), ease(0.16))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if s.queue_selected() == Some(id) {
                s.toggle_play();
            } else if s.queue_id(index) == Some(id) {
                s.play_song(index, tx);
            }
        })
        .child(art)
        .child(metadata)
        .child(
            row()
                .w(time_width)
                .center_y()
                .child(el().grow(1.))
                .child(if duration > 0. {
                    t.number(song_time(duration), color("#ffffffb8"))
                } else {
                    el()
                }),
        )
}

fn queue(s: &State, t: &Theme, order: Arc<[usize]>, w: f32, h: f32) -> El {
    let count = order.len();
    let (album, multi_disc) = same_record(s, &order);
    let folder = s.folder_queue();
    let mut total_duration = 0.;
    let mut all_known = count > 0;
    for &i in order.iter() {
        let dur = if let Some(f) = folder {
            f.tracks.get(i).map_or(0., |tr| {
                if s.queue_current() == Some(i) {
                    s.doc()
                        .and_then(|d| d.song.as_ref())
                        .unwrap_or(&tr.song)
                        .duration
                } else {
                    tr.song.duration
                }
            })
        } else {
            s.docs.get(i).map_or(0., |d| {
                d.song
                    .as_ref()
                    .map_or(0., |song| song.duration)
                    .max(d.data.duration())
            })
        };
        if dur > 0. {
            total_duration += dur;
        } else {
            all_known = false;
            break;
        }
    }
    let count_label = if all_known && total_duration > 0. {
        format!("{count} · {}", song_time(total_duration))
    } else {
        count.to_string()
    };
    let row_h = track_height(album);
    let height = (count as f32 * row_h).min((h - 44.).max(row_h));
    let keys = order.clone();
    let dark = Theme::new(false, w);
    let selected = s.queue_selected().map(|id| format!("song-{id}"));
    let list = col()
        .key("queue-items")
        .size(w, height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(16.)
        .child(
            col()
                .key("queue-rows")
                .w(w)
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    row_h,
                    move |s: &State, i| {
                        format!("song-{}", s.queue_id(keys[i]).unwrap_or_default()).into()
                    },
                    move |s: &State, i| track(s, &dark, order[i], i, w, album, multi_disc),
                )
                .virtual_overscan(0.5, 0.25)
                .reveal_selected(true)
                .virtual_selected_row(selected.as_deref()),
        );
    let shuffled = s.shuffle.is_some();
    col()
        .key("music-queue")
        .w(w)
        .gap(12.)
        .transition(rune::Transition::asymmetric(
            rune::Transition::offset(8., 0.).combined(rune::Transition::opacity()),
            rune::Transition::opacity(),
        ))
        .transition_motion(ease(0.18), ease(0.10))
        .child(
            row()
                .w_full()
                .center_y()
                .px(10.)
                .gap(8.)
                .child(t.label(if album { "Tracks" } else { "Queue" }, 18., 600., t.ink))
                .child(t.number(count_label, color("#ffffffa8")))
                .child(el().grow(1.))
                .child(
                    button("shuffle", "Shuffle queue (S)")
                        .size(30., 30.)
                        .radius(7.)
                        .checked(shuffled)
                        .fill(if shuffled {
                            color("#ffffff22")
                        } else {
                            Color::TRANSPARENT
                        })
                        .border(
                            1.,
                            if shuffled {
                                color("#ffffff28")
                            } else {
                                Color::TRANSPARENT
                            },
                        )
                        .on_press(State::toggle_shuffle)
                        .child(t.icon(
                            &s.icons.shuffle,
                            16.,
                            if shuffled { t.ink } else { color("#ffffffb8") },
                        )),
                ),
        )
        .child(list)
}

fn timeline(s: &State, d: &Doc, t: &Theme, w: f32) -> El {
    let progress = fraction(d);
    let x = progress * w;
    let span = d.data.duration();
    if d.video.remote() && span <= 0. {
        return live(t, w, 50., d.time);
    }
    let mut slider = el()
        .size(w, 26.)
        .hover_group()
        .role("slider")
        .range_value(d.time, 0., span)
        .a11y_value(song_time(d.time))
        .on_set_value(move |s: &mut State, v, _| {
            s.command(&format!("seek {:.4} absolute+exact", v.clamp(0., span)));
        });
    let wave_loading = s.player.waveform && !d.wave_done;
    let wave_failed = s.player.waveform && d.wave_done && d.preview.is_none();
    if let Some((px, ..)) = d.preview.as_ref().filter(|_| s.player.waveform) {
        let bars = |ink| {
            el().size(w, 26.)
                .pixels_fit(px, SurfaceFit::Stretch)
                .pixels_tint(ink)
                .absolute(0., 0.)
        };
        slider = slider
            .child(bars(color("#ffffff52")))
            .child(
                el().size(x, 26.)
                    .absolute(0., 0.)
                    .clip_rounded(0.)
                    .child(bars(t.ink)),
            )
            .child(
                el().size(2., 26.)
                    .radius(1.)
                    .absolute((x - 1.).clamp(0., (w - 2.).max(0.)), 0.)
                    .fill(color("#fff5e9"))
                    .shadow(0., 5., color("#00000060"))
                    .group_scale(1.12)
                    .group_motion(ease(0.09), ease(0.14)),
            );
    } else {
        let mut track = el()
            .size(w, 4.)
            .radius(2.)
            .absolute(0., 11.)
            .fill(color("#ffffff30"));
        if wave_loading {
            track = track.cycle(rune::Cycle {
                period: 1.4,
                phase: 0.,
                stops: &[(0., 0.35), (0.5, 0.9), (1., 0.35)],
                still: 0.65,
                fps: 30.,
            });
        }
        if wave_failed {
            slider = slider.help("Waveform unavailable for this track");
        }
        slider = slider
            .child(track)
            .child(ui::spectrum(el().size(x, 4.).radius(2.).absolute(0., 11.)))
            .child(
                el().size(12., 12.)
                    .radius(6.)
                    .absolute((x - 6.).clamp(0., (w - 12.).max(0.)), 7.)
                    .fill(color("#fff5e9"))
                    .shadow(1., 6., color("#00000050"))
                    .group_opacity(0.85, 1.)
                    .group_scale(1.15)
                    .group_motion(ease(0.09), ease(0.14)),
            );
    }
    let ink = color("#ffffffb8");
    let wave_status = if wave_loading {
        t.label("Loading waveform…", 11., 400., color("#ffffff78"))
    } else if wave_failed {
        t.label("Waveform unavailable", 11., 400., color("#ffffff5c"))
    } else {
        el()
    };
    col().w(w).gap(2.).child(seek(slider, s, d, t, w)).child(
        row()
            .center_y()
            .w_full()
            .child(t.number(song_time(d.time), ink))
            .child(el().grow(1.))
            .child(wave_status)
            .child(el().grow(1.))
            .child(
                button(
                    "viewer-duration",
                    if s.player.remaining {
                        "Show duration"
                    } else {
                        "Show remaining time"
                    },
                )
                .size(if span >= 3600. { 76. } else { 56. }, 24.)
                .child(el().grow(1.))
                .on_press(|s: &mut State| s.player.remaining = !s.player.remaining)
                .child(t.number(
                    if s.player.remaining {
                        format!("−{}", song_time((span - d.time).max(0.).ceil()))
                    } else {
                        song_time(span)
                    },
                    ink,
                )),
            ),
    )
}

fn controls(s: &State, d: &Doc, t: &Theme, w: f32, multiple: bool) -> El {
    let repeat = s.repeat_mode(d);
    let ic = &s.icons;
    let wing = if w < 276. { 44. } else { 50. };
    let center_gap = if w < 276. { 4. } else { 10. };
    let skip = |forward: bool| {
        let (key, label, icon) = match (forward, multiple) {
            (true, true) => ("viewer-forward", "Next track (N)", &ic.forward),
            (false, true) => ("viewer-back", "Previous track (P)", &ic.rewind),
            (true, false) => ("viewer-forward", "Forward 5 seconds (→)", &ic.forward),
            _ => ("viewer-back", "Back 5 seconds (←)", &ic.rewind),
        };
        button(key, label)
            .size(42., 42.)
            .radius(21.)
            .hover(color("#ffffff16"))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if forward {
                    if !s.step_song(true, true, tx) {
                        s.skip(5.);
                    }
                } else if !s.prev_song(tx) {
                    s.skip(-5.);
                }
            })
            .child(t.icon(icon, 29., color("#fffffff2")))
    };
    let rate_active = d.playback_rate != 1.;
    let repeat_active = repeat != Repeat::Off;
    let mut repeat_btn = button("viewer-repeat", &format!("{} (L)", repeat.label()))
        .size(32., 32.)
        .radius(8.)
        .checked(repeat_active)
        .fill(if repeat_active {
            color("#ffffff22")
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.,
            if repeat_active {
                color("#ffffff28")
            } else {
                Color::TRANSPARENT
            },
        )
        .on_press(State::repeat)
        .child(t.icon(
            &ic.repeat,
            17.,
            if repeat_active {
                color("#fff5e9")
            } else {
                color("#ffffffa6")
            },
        ));
    if repeat == Repeat::Track {
        repeat_btn = repeat_btn.child(
            row()
                .size(13., 13.)
                .radius(6.5)
                .absolute(18., 1.)
                .center()
                .fill(color("#fff5e9"))
                .border(1., color("#121319"))
                .inert()
                .child(t.label("1", 9., 700., color("#121319"))),
        );
    }
    row()
        .w(w)
        .center_y()
        .child(
            button(
                "viewer-rate",
                "Playback speed ([ / ]) · Shift-click slower · Right-click to reset",
            )
            .w(wing)
            .h(30.)
            .radius(7.)
            .fill(if rate_active {
                color("#ffffff1c")
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.,
                if rate_active {
                    color("#ffffff28")
                } else {
                    Color::TRANSPARENT
                },
            )
            .on_secondary_press(|s: &mut State, _, _| s.rate(1.))
            .on_press_with(rune::Mods::SHIFT, |s: &mut State| s.rate_step(false))
            .on_press(State::rate_next)
            .child(t.label(
                format!("{}×", d.playback_rate),
                13.5,
                500.,
                if rate_active {
                    color("#fff5e9")
                } else {
                    color("#ffffffa6")
                },
            )),
        )
        .child(el().grow(1.))
        .child(
            row()
                .center_y()
                .gap(center_gap)
                .child(skip(false))
                .child(play_button(s, t, true))
                .child(skip(true)),
        )
        .child(el().grow(1.))
        .child(row().w(wing).center().child(repeat_btn))
}

#[derive(Debug, Clone, Copy)]
struct MusicLayout {
    size: f32,
    width: f32,
    gap: f32,
    queue_w: f32,
    queue_h: f32,
    top_reserve: f32,
    bottom_margin: f32,
    title_size: f32,
    detail_size: f32,
    art_gap: f32,
    timeline_gap: f32,
    controls_gap: f32,
}

fn compute_layout(w: f32, h: f32, show_queue: bool) -> MusicLayout {
    // Interpolate vertical spacing around the sleeve so it grows smoothly as
    // the window gets taller while staying clear of the 49px top bar.
    let room = ((h - 420.) / 220.).clamp(0., 1.);
    let spacing = |small: f32, large: f32| (small + (large - small) * room).round();
    let title_size = spacing(19., 24.);
    let detail_size = spacing(14., 15.);
    let art_gap = spacing(12., 18.);
    let timeline_gap = spacing(14., 18.);
    let controls_gap = spacing(6., 10.);
    // Top toolbar sits at y=11 with height=38 (bottom=49). Reserve clearance
    // above and a modest bottom margin so the sleeve never overlaps it.
    let top_reserve = spacing(60., 68.);
    let bottom_margin = spacing(16., 24.);
    let chrome_h = art_gap
        + (title_size * 1.32).round()
        + 3.
        + (detail_size * 1.35).round()
        + timeline_gap
        + 52. // timeline: 26 slider + 2 gap + 24 readout
        + controls_gap
        + 54.; // play button height
    let max_h_size = (h - top_reserve - bottom_margin - chrome_h).max(120.);
    let side_pad = 24.;
    let usable = (w - 2. * side_pad).max(0.);
    let mut gap = (w * 0.068).round().clamp(28., 88.);
    let (max_width, queue_w) = if show_queue {
        gap = gap.min((usable * 0.09).round().max(16.));
        let max_player = (w * 0.36).round().clamp(280., 392.);
        let preferred_queue = (w * 0.42).round().min(440.);
        let min_queue = 240_f32;
        let player_cap = (usable - gap - min_queue).max(240.).min(max_player);
        let queue_w = (usable - gap - player_cap)
            .min(preferred_queue)
            .max(min_queue.min((usable - gap - 240.).max(160.)));
        (player_cap, queue_w.round())
    } else {
        (
            (w * 0.42)
                .round()
                .clamp(312., 408.)
                .min(usable.max(240.)),
            0.,
        )
    };
    let size = max_h_size.min(max_width).round().max(120.);
    let width = size.max(if show_queue {
        280_f32.min(max_width)
    } else {
        280_f32.min(usable.max(240.))
    });
    let queue_h = (h - top_reserve - bottom_margin).max(120.);
    MusicLayout {
        size,
        width,
        gap,
        queue_w,
        queue_h,
        top_reserve,
        bottom_margin,
        title_size,
        detail_size,
        art_gap,
        timeline_gap,
        controls_gap,
    }
}

fn format_detail_help(detail: &str, codec: &str, sample_rate: u32, channels: u32) -> String {
    let mut parts = vec![detail.to_owned()];
    let codec = codec.trim();
    if !codec.is_empty() {
        parts.push(codec.to_uppercase());
    }
    if sample_rate > 0 {
        parts.push(format!("{} kHz", sample_rate as f32 / 1000.));
    }
    match channels {
        1 => parts.push("Mono".into()),
        2 => parts.push("Stereo".into()),
        n if n > 2 => parts.push(format!("{n} channels")),
        _ => {}
    }
    parts.join("  ·  ")
}

pub(super) fn player(s: &State, d: &Doc, t: &Theme, w: f32, h: f32, fullscreen: bool) -> El {
    let order = s.queue();
    let multiple = order.len() > 1;
    let show_queue = multiple && !s.player.queue_hidden;
    let layout = compute_layout(w, h, show_queue);
    let size = layout.size;
    let width = layout.width;
    let mut stage = el()
        .key("audio-player")
        .size(w, h)
        .center()
        .fill(color("#0b0c15"))
        .on_wheel(|s: &mut State, e: rune::WheelEvent, tx| {
            if e.dy == 0. {
                return false;
            }
            let level = s.player.gain()
                + if e.notch {
                    e.dy.signum() * 0.05
                } else {
                    e.dy / 500.
                };
            s.adjust_volume(Some(level));
            s.player.flash(Readout::Volume, tx);
            true
        });
    let mut jacket = el()
        .size(size, size)
        .center()
        .radius(14.)
        .fill(color("#131522"))
        .border(1., color("#ffffff18"))
        .shadow(14., 40., color("#00000066"))
        .child(
            t.icon(
                &s.icons.audio_lines,
                (size * 0.24).round().clamp(36., 76.),
                color("#ffffff2c"),
            )
            .inert(),
        );
    if let Some(bg) = d.song.as_ref().and_then(|song| song.backdrop.as_ref()) {
        stage = stage.child(
            el().key(format!("music-backdrop-{}", d.id))
                .size(w, h)
                .absolute(0., 0.)
                .transition(rune::Transition::opacity())
                .transition_motion(ease(0.2), ease(0.12))
                .pixels_fit(bg, SurfaceFit::Stretch),
        );
    }
    // A queued thumbnail stays visible until the full cover finishes decoding.
    if let Some(cover) = d
        .song
        .as_ref()
        .and_then(|song| song.art.as_ref().or(song.thumb.as_ref()))
    {
        jacket = el()
            .key(format!("sleeve-{}", d.id))
            .size(size, size)
            .transition(rune::Transition::opacity())
            .transition_motion(ease(0.2), ease(0.12))
            .radius(14.)
            .shadow(16., 44., color("#00000070"))
            .child(
                el().size(size, size)
                    .radius(14.)
                    .clip_rounded(14.)
                    .border(1., color("#ffffff1e"))
                    .pixels_fit(cover, SurfaceFit::Fill),
            );
    }
    let jacket_badge = (size * 0.2).round().clamp(40., 56.);
    jacket = jacket.hover_group().child(
        row()
            .size(jacket_badge, jacket_badge)
            .radius(jacket_badge / 2.)
            .absolute((size - jacket_badge) / 2., (size - jacket_badge) / 2.)
            .center()
            .fill(color("#121319b8"))
            .border(1., color("#ffffff2e"))
            .shadow(4., 14., color("#00000055"))
            .group_opacity(0., 1.)
            .group_scale(1.06)
            .group_motion(ease(0.12), ease(0.16))
            .inert()
            .child(t.icon(
                if s.playing {
                    &s.icons.pause
                } else {
                    &s.icons.play
                },
                (jacket_badge * 0.56).round(),
                color("#ffffff"),
            )),
    );
    let mut tools = row().center_y().h(38.).px(6.).gap(4.).child(
        button("show-waveform", "Waveform timeline (W)")
            .size(30., 28.)
            .radius(7.)
            .checked(s.player.waveform)
            .fill(if s.player.waveform {
                color("#ffffff22")
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.,
                if s.player.waveform {
                    color("#ffffff28")
                } else {
                    Color::TRANSPARENT
                },
            )
            .on_press(|s: &mut State| {
                s.player.waveform = !s.player.waveform;
                if s.player.waveform {
                    s.request_wave();
                }
            })
            .child(t.icon(
                &s.icons.audio_lines,
                16.,
                if s.player.waveform {
                    t.ink
                } else {
                    color("#ffffffb8")
                },
            )),
    );
    if multiple {
        tools = tools.child(
            button(
                "show-queue",
                if show_queue {
                    "Hide queue (Q)"
                } else {
                    "Show queue (Q)"
                },
            )
            .size(30., 28.)
            .radius(7.)
            .checked(show_queue)
            .fill(if show_queue {
                color("#ffffff22")
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.,
                if show_queue {
                    color("#ffffff28")
                } else {
                    Color::TRANSPARENT
                },
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.player.queue_hidden = !s.player.queue_hidden;
                tx.animated();
                if !s.player.queue_hidden
                    && let Some(id) = s.queue_selected()
                {
                    tx.scroll_into_view(format!("song-{id}"));
                }
            })
            .child(t.icon(
                &s.icons.queue,
                16.,
                if show_queue {
                    t.ink
                } else {
                    color("#ffffffb8")
                },
            )),
        );
    }
    tools = tools.child(focus_button(s, t, fullscreen).size(30., 28.).radius(7.));
    let top = row()
        .key("music-tools")
        .absolute(16., 11.)
        .w((w - 32.).max(0.))
        .center_y()
        .gap(4.)
        .child(volume_controls(s, d, t))
        .child(el().grow(1.))
        .child(tools);

    let title = d.song_title();
    let detail = d.song_credit();
    let info = &d.data.info;
    let credited = d
        .song
        .as_ref()
        .is_some_and(|song| !song.artist.is_empty() || !song.album.is_empty());
    let detail_help = if credited && (info.sample_rate > 0 || info.channels > 0) {
        format_detail_help(&detail, &info.audio_codec, info.sample_rate, info.channels)
    } else {
        detail.clone()
    };
    let name = t
        .label(title.clone(), layout.title_size, 600., t.ink)
        .w(width)
        .truncate_fade()
        .help(title);
    let player = col()
        .key("now-playing")
        .animate_layout()
        .frame_motion(ease(0.20))
        .w(width)
        .items_center()
        .child(
            jacket
                .cursor(Cursor::Pointer)
                .label(if s.playing { "Pause" } else { "Play" })
                .on_background_press(State::toggle_play)
                .animated_changes()
                .scale(if s.playing { 1. } else { 0.965 })
                .scale_motion(ease(0.23)),
        )
        .child(el().h(layout.art_gap))
        .child(
            col().w_full().gap(3.).child(name).child(
                t.label(
                    detail.clone(),
                    layout.detail_size,
                    400.,
                    color("#ffffffbf"),
                )
                .w(width)
                .truncate_fade()
                .help(detail_help),
            ),
        )
        .child(el().h(layout.timeline_gap))
        .child(timeline(s, d, t, width))
        .child(el().h(layout.controls_gap))
        .child(controls(s, d, t, width, multiple));
    let mut content = row().center_y().gap(layout.gap).child(player);
    if show_queue {
        content = content.child(queue(s, t, order, layout.queue_w, layout.queue_h));
    }
    stage
        .child(
            col()
                .key("music-content")
                .size(w, h)
                .child(el().h(layout.top_reserve))
                .child(
                    col()
                        .w(w)
                        .h((h - layout.top_reserve - layout.bottom_margin).max(0.))
                        .center()
                        .child(content),
                ),
        )
        .child(top)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn song_time_keeps_seconds_padded_and_supports_long_recordings() {
        assert_eq!(song_time(0.), "0:00");
        assert_eq!(song_time(185.4), "3:05");
        assert_eq!(song_time(3599.9), "59:59");
        assert_eq!(song_time(3601.), "1:00:01");
    }

    #[test]
    fn compact_tracks_require_a_shared_album_artist_and_disc() {
        let mut s = State::new();
        for i in 0..2 {
            let mut d = State::make_doc(i, None, format!("song {i}"), Kind::Audio);
            d.song = Some(music::Song {
                artist: "North Atlas".into(),
                album: "Fjord".into(),
                ..Default::default()
            });
            s.docs.push(d);
        }
        assert_eq!(same_record(&s, &[1, 0]), (true, false));
        s.docs[1].song.as_mut().unwrap().artist.clear();
        assert_eq!(same_record(&s, &[0, 1]), (false, false));
        // Compilations with distinct per-track artists still group by album_artist.
        s.docs[0].song.as_mut().unwrap().album_artist = "Various Artists".into();
        s.docs[1].song.as_mut().unwrap().album_artist = "Various Artists".into();
        s.docs[1].song.as_mut().unwrap().artist = "Guest Artist".into();
        assert_eq!(same_record(&s, &[0, 1]), (true, false));
        // Multi-disc releases stay compact and flag multi_disc.
        s.docs[1].song = s.docs[0].song.clone();
        s.docs[1].song.as_mut().unwrap().disc = Some(1);
        assert_eq!(same_record(&s, &[0, 1]), (true, false));
        s.docs[1].song.as_mut().unwrap().disc = Some(2);
        assert_eq!(same_record(&s, &[0, 1]), (true, true));
        s.docs[1].song = None;
        assert_eq!(same_record(&s, &[0, 1]), (false, false));
    }

    #[test]
    fn layout_clears_top_bar_and_fits_horizontally_across_window_sizes() {
        for (w, h) in [(680., 460.), (540., 460.), (1280., 720.), (900., 1000.)] {
            for show_queue in [false, true] {
                let l = compute_layout(w, h, show_queue);
                assert!(l.top_reserve >= 60., "top reserve too tight at {w}x{h}");
                assert!(l.size >= 120., "sleeve collapsed at {w}x{h}");
                let total_w = if show_queue {
                    l.width + l.gap + l.queue_w
                } else {
                    l.width
                };
                assert!(
                    total_w <= w,
                    "overflow ({total_w} > {w}) at {w}x{h}, queue={show_queue}"
                );
                let chrome_h = l.art_gap
                    + (l.title_size * 1.32).round()
                    + 3.
                    + (l.detail_size * 1.35).round()
                    + l.timeline_gap
                    + 52.
                    + l.controls_gap
                    + 54.;
                assert!(
                    l.top_reserve + l.size + chrome_h + l.bottom_margin <= h + 1.,
                    "vertical overflow at {w}x{h}, queue={show_queue}"
                );
            }
        }
    }

    #[test]
    fn detail_help_formats_channels_and_omits_empty_codec() {
        assert_eq!(
            format_detail_help("Artist — Album", "flac", 44100, 2),
            "Artist — Album  ·  FLAC  ·  44.1 kHz  ·  Stereo"
        );
        assert_eq!(
            format_detail_help("Artist — Album", "", 48000, 1),
            "Artist — Album  ·  48 kHz  ·  Mono"
        );
        assert_eq!(
            format_detail_help("Artist — Album", "aac", 0, 6),
            "Artist — Album  ·  AAC  ·  6 channels"
        );
    }
}
