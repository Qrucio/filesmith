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
    let measure = w - 2. * (pad + gap) - art_size - time_width;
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
                t.number(text, color("#ffffffaa"))
            })
            .group_opacity(1., 0.),
        );
    }
    let action = if playing {
        &s.icons.pause
    } else {
        &s.icons.play
    };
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
            .child(t.icon(action, 22., color("#ffffff"))),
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
    let height = ((h - 44.) / row_h).floor().max(1.).min(count as f32) * row_h;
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
                    .absolute(x - 1., 0.)
                    .fill(t.ink),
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
                .size(if span >= 3600. { 76. } else { 56. }, 22.)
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
    let skip = |forward: bool| {
        let (key, label, icon) = match (forward, multiple) {
            (true, true) => ("viewer-forward", "Next track", &ic.forward),
            (false, true) => ("viewer-back", "Previous track", &ic.rewind),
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
    row()
        .w(w)
        .center_y()
        .child(
            button(
                "viewer-rate",
                "Playback speed ([ / ]) · Shift-click slower · Right-click to reset",
            )
            .w(44.)
            .h(30.)
            .radius(7.)
            .fill(if rate_active {
                color("#ffffff1c")
            } else {
                Color::TRANSPARENT
            })
            .on_secondary_press(|s: &mut State, _, _| s.rate(1.))
            .on_press_with(rune::Mods::SHIFT, |s: &mut State| s.rate_step(false))
            .on_press(State::rate_next)
            .child(t.label(
                format!("{}×", d.playback_rate),
                14.,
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
                .gap(10.)
                .child(skip(false))
                .child(play_button(s, t, true))
                .child(skip(true)),
        )
        .child(el().grow(1.))
        .child(
            row().w(44.).center().child(
                button("viewer-repeat", &format!("{} (L)", repeat.label()))
                    .size(32., 32.)
                    .radius(8.)
                    .checked(repeat != Repeat::Off)
                    .fill(if repeat != Repeat::Off {
                        color("#ffffff22")
                    } else {
                        Color::TRANSPARENT
                    })
                    .on_press(State::repeat)
                    .child(t.icon(
                        &ic.repeat,
                        17.,
                        if repeat != Repeat::Off {
                            color("#fff5e9")
                        } else {
                            color("#ffffffa6")
                        },
                    )),
            ),
        )
}

pub(super) fn player(s: &State, d: &Doc, t: &Theme, w: f32, h: f32, fullscreen: bool) -> El {
    let order = s.queue();
    let multiple = order.len() > 1;
    let show_queue = multiple && !s.player.queue_hidden;
    // Interpolate the space around the sleeve so it keeps growing as the
    // window gets taller, including across the old compact layout breakpoint.
    let room = ((h - 420.) / 220.).clamp(0., 1.);
    let spacing = |small: f32, large: f32| (small + (large - small) * room).round();
    let gap = (w * 0.068).round().clamp(28., 88.);
    let max_width = if show_queue {
        (w * 0.36).round().clamp(280., 392.)
    } else {
        (w * 0.42).round().clamp(312., 408.)
    };
    let size = (h - spacing(224., 278.)).min(max_width).round().max(160.);
    let width = size.max(280.);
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
        .radius(14.)
        .fill(color("#131522"))
        .border(1., color("#ffffff18"))
        .shadow(14., 40., color("#00000066"));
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
    let mut top = row()
        .key("music-tools")
        .absolute(16., 11.)
        .w(w - 32.)
        .center_y()
        .gap(4.)
        .child(volume_controls(s, d, t))
        .child(el().grow(1.))
        .child(tools);
    if show_open(s, fullscreen) {
        top = top
            .child(t.vdivider(16.).fill(color("#ffffff21")))
            .child(el().w(2.))
            .child(open_button(s, t));
    }

    let title = d.song_title();
    let detail = d.song_credit();
    let info = &d.data.info;
    let credited = d
        .song
        .as_ref()
        .is_some_and(|song| !song.artist.is_empty() || !song.album.is_empty());
    let detail_help = if credited && info.sample_rate > 0 && info.channels > 0 {
        format!(
            "{}  ·  {}  ·  {} kHz  ·  {} channels",
            detail,
            info.audio_codec.to_uppercase(),
            info.sample_rate as f32 / 1000.,
            info.channels
        )
    } else {
        detail.clone()
    };
    let name = t
        .label(title.clone(), spacing(19., 24.), 600., t.ink)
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
        .child(el().h(spacing(12., 18.)))
        .child(
            col().w_full().gap(3.).child(name).child(
                t.label(detail.clone(), spacing(14., 15.), 400., color("#ffffffbf"))
                    .w(width)
                    .truncate_fade()
                    .help(detail_help),
            ),
        )
        .child(el().h(spacing(16., 18.)))
        .child(timeline(s, d, t, width))
        .child(el().h(spacing(6., 10.)))
        .child(controls(s, d, t, width, multiple));
    let mut content = row().center_y().gap(gap).child(player);
    if show_queue {
        content = content.child(queue(s, t, order, (w * 0.42).round().min(440.), h - 88.));
    }
    stage
        .child(
            col()
                .key("music-content")
                .size(w, h)
                .center()
                .child(el().h(spacing(44., 28.)))
                .child(content),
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
}
