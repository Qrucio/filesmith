use super::*;
mod episodes;
mod image_view;
pub(crate) use image_view::ImagePreferences;
mod music_view;
use ui::{ease, floating};

const IDLE: f64 = 2.2;
const HIDE_CONTROLS: rune::WakeKey = rune::WakeKey::new(1);

const HIDE_READOUT: rune::WakeKey = rune::WakeKey::new(71);
const HIDE_RESUME: rune::WakeKey = rune::WakeKey::new(72);
const RESUME_PROMPT_SECS: f64 = 14.0;
const RESUME_MIN_SECS: f64 = 5.0;

#[derive(Clone, Copy)]
enum Readout {
    Volume,
    Seek,
    Speed,
    Playback,
    Repeat,
    SubtitleTime,
    Loop,
    AudioTrack,
    SubTrack,
    SubVisibility,
    Shuffle,
    Waveform,
    Backdrop,
}

// These marks belong to the current mpv instance. Leaving the tab drops both.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Loop {
    #[default]
    Off,
    Start(f64),
    Range(f64, f64),
}
impl Loop {
    fn next(self, at: f64) -> Self {
        match self {
            Self::Off => Self::Start(at),
            Self::Start(a) if (at - a).abs() < 0.01 => Self::Off,
            Self::Start(a) => Self::Range(a.min(at), a.max(at)),
            Self::Range(..) => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Repeat {
    #[default]
    Off,
    Queue,
    Track,
}

impl Repeat {
    fn next(self, multiple: bool) -> Self {
        match self {
            Self::Off if multiple => Self::Queue,
            Self::Off | Self::Queue => Self::Track,
            Self::Track => Self::Off,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Off => "Repeat off",
            Self::Queue => "Repeat queue",
            Self::Track => "Repeat track",
        }
    }
}

pub(super) struct Player {
    pub(super) audio_repeat: Repeat,
    backdrop: image_view::Backdrop,
    pub episodes_open: bool,
    pub tracks_open: bool,
    pub waveform: bool,
    pub(super) queue_hidden: bool,
    pub(super) volume: f32,
    pub(super) muted: bool,
    over_controls: bool,
    keyboard_controls: bool,
    hide_at: Option<f64>,
    seek_hover: Option<f32>,
    pub(super) remaining: bool,
    readout: Option<(Readout, f64)>,
    marks: Loop,
    fine_seek: bool,
    pub(super) sub_hidden: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            audio_repeat: Repeat::Off,
            backdrop: Default::default(),
            episodes_open: false,
            tracks_open: false,
            waveform: false,
            queue_hidden: false,
            volume: 1.,
            muted: false,
            over_controls: false,
            keyboard_controls: false,
            hide_at: None,
            seek_hover: None,
            remaining: false,
            readout: None,
            marks: Loop::Off,
            fine_seek: false,
            sub_hidden: false,
        }
    }
}

impl Player {
    pub fn reset_view(&mut self) {
        self.episodes_open = false;
        self.tracks_open = false;
        self.over_controls = false;
        self.keyboard_controls = false;
        self.hide_at = None;
        self.seek_hover = None;
        self.readout = None;
        self.marks = Loop::Off;
        self.fine_seek = false;
        self.sub_hidden = false;
    }

    fn controls_visible(&self, d: &Doc) -> bool {
        self.tracks_open
            || self.episodes_open
            || self.over_controls
            || self.keyboard_controls
            || d.scrubbing
            || d.video.buffering
            || self.hide_at.is_some()
    }

    pub fn gain(&self) -> f32 {
        if self.muted { 0. } else { self.volume }
    }

    fn flash(&mut self, kind: Readout, tx: &mut Tx) {
        let deadline = tx.clock() + 0.95;
        self.readout = Some((kind, deadline));
        tx.wake_at_key(HIDE_READOUT, deadline);
    }

    pub fn show_controls(&mut self, tx: &mut Tx) {
        let deadline = tx.clock() + IDLE;
        self.hide_at = Some(deadline);
        tx.wake_at_key(HIDE_CONTROLS, deadline);
    }
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if s.player
        .readout
        .is_some_and(|(_, deadline)| now >= deadline)
    {
        s.player.readout = None;
        changed = true;
    }
    if s.player.hide_at.is_some_and(|deadline| now >= deadline) {
        s.player.hide_at = None;
        changed |= s.doc().is_some_and(|d| {
            !s.player.controls_visible(d) && matches!(d.kind(), Kind::Image | Kind::Video)
        });
    }
    if let Some(d) = s
        .doc_mut()
        .filter(|d| d.kind() == Kind::Video && !d.video.resume_dismissed)
        && d.video.resume_hide_at.is_some_and(|deadline| now >= deadline)
    {
        d.video.resume_dismissed = true;
        d.video.resume_hide_at = None;
        changed = true;
    }
    if changed {
        tx.animated();
    }
    changed
}

impl State {
    pub(super) fn command(&self, cmd: &str) {
        if let Some(player) = &self.playback {
            player.command(cmd);
        }
    }
    pub(super) fn resume_playback(&self) {
        if let Some(d) = self.doc()
            && d.data.duration() > 0.
            && d.time >= d.data.duration() - 0.05
        {
            self.command("seek 0 absolute+exact");
        }
        self.command("set pause no");
    }
    fn sync_sub(&mut self, step: i32) {
        let Some(d) = self.doc_mut() else { return };
        d.video.delay = if step == 0 {
            0
        } else {
            (d.video.delay + step).clamp(-6000, 6000)
        };
        let delay = d.video.delay;
        self.command(&format!("set sub-delay {:.1}", delay as f32 / 10.));
    }
    fn toggle_play(&mut self) {
        if self.playing {
            self.command("set pause yes");
        } else {
            self.resume_playback();
        }
    }
    fn rate(&mut self, value: f32) {
        let value = value.clamp(0.25, 4.);
        if let Some(d) = self.doc_mut() {
            d.playback_rate = value;
        }
        self.command(&format!("set speed {value}"));
    }
    fn rate_step(&mut self, forward: bool) {
        const STOPS: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0];
        if let Some(d) = self.doc() {
            let current = d.playback_rate;
            let next = if forward {
                STOPS
                    .iter()
                    .copied()
                    .find(|&v| v > current + 1e-4)
                    .unwrap_or(*STOPS.last().unwrap())
            } else {
                STOPS
                    .iter()
                    .rev()
                    .copied()
                    .find(|&v| v < current - 1e-4)
                    .unwrap_or(STOPS[0])
            };
            self.rate(next);
        }
    }
    fn rate_next(&mut self) {
        self.rate_step(true);
    }
    fn toggle_shuffle(&mut self, tx: &mut Tx) {
        self.shuffle = if self.shuffle.is_some() {
            None
        } else {
            self.queue_selected()
                .map(|id| (id, std::hash::RandomState::new()))
        };
        if let Some(id) = self.queue_selected() {
            tx.scroll_into_view(format!("song-{id}"));
        }
    }
    pub(super) fn repeat_mode(&self, d: &Doc) -> Repeat {
        match d.kind() {
            Kind::Audio if self.player.audio_repeat == Repeat::Queue && self.queue().len() < 2 => {
                Repeat::Off
            }
            Kind::Audio => self.player.audio_repeat,
            _ if d.data.loop_play => Repeat::Track,
            _ => Repeat::Off,
        }
    }
    fn repeat(&mut self, tx: &mut Tx) {
        let Some(d) = self.doc() else { return };
        let audio = d.kind() == Kind::Audio;
        let mode = self.repeat_mode(d).next(audio && self.queue().len() > 1);
        if audio {
            self.player.audio_repeat = mode;
        } else if let Some(d) = self.doc_mut() {
            d.data.loop_play = mode == Repeat::Track;
        }
        self.command(if mode == Repeat::Track {
            "set loop-file inf"
        } else {
            "set loop-file no"
        });
        self.player.flash(Readout::Repeat, tx);
    }
    fn mark_loop(&mut self, at: f64) {
        let next = self.player.marks.next(at);
        match next {
            Loop::Start(_) => {}
            Loop::Range(a, b) => {
                self.command(&format!("set ab-loop-a {a:.4}"));
                self.command(&format!("set ab-loop-b {b:.4}"));
                self.command(&format!("seek {a:.4} absolute+exact"));
            }
            Loop::Off => {
                self.command("set ab-loop-b no");
                self.command("set ab-loop-a no");
            }
        }
        self.player.marks = next;
    }
    fn scrub(&mut self, drag: &mut Drag, span: f64, video: bool) {
        if drag.phase == Phase::Down {
            drag.data = if self.playing { 1. } else { 0. };
            drag.data_xy[0] = self.doc().map_or(0., |d| d.time as f32);
            self.command("set pause yes");
        }
        let released = drag.phase == Phase::Up || drag.cancelled();
        let time = if drag.cancelled() {
            drag.data_xy[0] as f64
        } else if video {
            span * seek_fraction(scrub_x(drag), drag.w, RAIL_INSET) as f64
        } else {
            span * seek_fraction(drag.x, drag.w, 0.) as f64
        };
        if let Some(d) = self.doc_mut() {
            d.scrubbing = !released;
            d.time = time;
            if released && video && !drag.cancelled() && !d.video.resume_dismissed {
                d.video.resume_dismissed = true;
                d.video.resume_hide_at = None;
            }
        }
        // Fine adjustments need the actual frame, even across a long GOP.
        self.player.fine_seek = !released && video && drag.dy <= -56.;
        let mode = if released || self.player.fine_seek {
            "absolute+exact"
        } else {
            "absolute+keyframes"
        };
        self.command(&format!("seek {time:.4} {mode}"));
        if released && drag.data == 1. {
            self.command("set pause no");
        }
    }
    fn dismiss_resume(&mut self) {
        if let Some(d) = self.doc_mut()
            && d.kind() == Kind::Video
            && !d.video.resume_dismissed
        {
            d.video.resume_dismissed = true;
            d.video.resume_hide_at = None;
        }
    }
    fn skip(&mut self, by: f64) {
        self.dismiss_resume();
        self.command(&format!("seek {by} relative+exact"));
    }
    pub(super) fn toggle_focus(&mut self, tx: &mut Tx) {
        self.tab_menu = None;
        tx.toggle_full_screen();
        self.player.show_controls(tx);
        tx.instant();
    }

    fn sync_audio_gain(&self) {
        let gain = self.player.gain();
        if gain == 0. {
            // Mute the OS audio sink immediately (not only software volume) so
            // pre-buffered audio never bursts out when resuming from pause.
            self.command("set mute yes");
            self.command("set volume 0");
        } else {
            self.command(&format!("set volume {}", 100. * gain));
            self.command("set mute no");
        }
    }

    fn adjust_volume(&mut self, level: Option<f32>) {
        if let Some(v) = level {
            self.player.volume = v.clamp(0., 1.);
            self.player.muted = false;
        } else if self.player.volume == 0. {
            self.player.volume = 1.;
            self.player.muted = false;
        } else {
            self.player.muted = !self.player.muted;
        }

        self.sync_audio_gain();
    }
    pub(super) fn viewer_key(&mut self, key: &Key, tx: &mut Tx) -> bool {
        let Some(d) = self
            .doc()
            .filter(|d| !d.loading && matches!(d.kind(), Kind::Audio | Kind::Image | Kind::Video))
        else {
            return false;
        };
        let image = d.kind() == Kind::Image;
        // Keep the picture clear on repeated keyboard adjustments. The pointer
        // still reveals the complete transport and owns its own idle timer.
        let video = d.kind() == Kind::Video;
        let audio = d.kind() == Kind::Audio;
        let has_episodes = video && d.video.items.len() > 1;
        let visible = self.player.controls_visible(d);
        let playback_rate = d.playback_rate;
        let time = d.time;
        let has_sub = !d.tracks[1].is_empty() && d.tracks[1] != "no";
        if has_episodes {
            match key {
                Key::Text(c) if c.eq_ignore_ascii_case("e") => {
                    episodes::toggle(self, tx);
                    return true;
                }
                Key::Text(c)
                    if c.eq_ignore_ascii_case("n") || c.eq_ignore_ascii_case("p") =>
                {
                    self.episode_by(if c.eq_ignore_ascii_case("n") { 1 } else { -1 });
                    self.reveal(tx);
                    return true;
                }
                Key::Media(rune::MediaKey::Next | rune::MediaKey::Previous) => {
                    self.episode_by(if matches!(key, Key::Media(rune::MediaKey::Next)) {
                        1
                    } else {
                        -1
                    });
                    self.reveal(tx);
                    return true;
                }
                _ => {}
            }
        }
        if audio {
            let queue_len = self.queue().len();
            match key {
                Key::Text(c)
                    if queue_len > 1
                        && (c.eq_ignore_ascii_case("n") || c.eq_ignore_ascii_case("p")) =>
                {
                    if c.eq_ignore_ascii_case("n") {
                        self.step_song(true, true, tx);
                    } else {
                        self.prev_song(tx);
                    }
                    return true;
                }
                Key::Text(c) if queue_len > 1 && c.eq_ignore_ascii_case("s") => {
                    self.toggle_shuffle(tx);
                    self.player.flash(Readout::Shuffle, tx);
                    return true;
                }
                Key::Text(c) if c.eq_ignore_ascii_case("w") => {
                    self.player.waveform = !self.player.waveform;
                    if self.player.waveform {
                        self.request_wave();
                    }
                    self.player.flash(Readout::Waveform, tx);
                    return true;
                }
                Key::Text(c) if queue_len > 1 && c.eq_ignore_ascii_case("q") => {
                    self.player.queue_hidden = !self.player.queue_hidden;
                    tx.animated();
                    if !self.player.queue_hidden
                        && let Some(id) = self.queue_selected()
                    {
                        tx.scroll_into_view(format!("song-{id}"));
                    }
                    return true;
                }
                Key::Media(rune::MediaKey::Next | rune::MediaKey::Previous)
                    if queue_len > 1 =>
                {
                    if matches!(key, Key::Media(rune::MediaKey::Next)) {
                        self.step_song(true, true, tx);
                    } else {
                        self.prev_song(tx);
                    }
                    return true;
                }
                _ => {}
            }
        }
        let feedback = match key {
            Key::Text(c) if c.eq_ignore_ascii_case("f") => {
                self.toggle_focus(tx);
                return true;
            }
            Key::Tab if (image || video) && !visible => {
                self.player.show_controls(tx);
                tx.focus(
                    if image {
                        "viewer-actual"
                    } else {
                        "viewer-play"
                    },
                    true,
                );
                return true;
            }
            _ if image => return image_view::key(self, key, tx),
            Key::Left | Key::Right => {
                self.skip(if matches!(key, Key::Left) { -5. } else { 5. });
                Readout::Seek
            }
            Key::Up | Key::Down => {
                let step = if matches!(key, Key::Up) { 0.05 } else { -0.05 };
                self.adjust_volume(Some(self.player.gain() + step));
                Readout::Volume
            }
            Key::Media(
                rune::MediaKey::PlayPause | rune::MediaKey::Play | rune::MediaKey::Pause,
            ) => {
                match key {
                    Key::Media(rune::MediaKey::Play) => self.command("set pause no"),
                    Key::Media(rune::MediaKey::Pause) => self.command("set pause yes"),
                    _ => self.toggle_play(),
                }
                Readout::Playback
            }
            Key::PageUp | Key::Media(rune::MediaKey::Previous) => {
                self.dismiss_resume();
                self.command("add chapter -1");
                Readout::Seek
            }
            Key::PageDown | Key::Media(rune::MediaKey::Next) => {
                self.dismiss_resume();
                self.command("add chapter 1");
                Readout::Seek
            }
            Key::Home => {
                self.dismiss_resume();
                self.command("seek 0 absolute+exact");
                Readout::Seek
            }
            Key::Backspace => {
                self.rate(1.);
                Readout::Speed
            }
            Key::Text(c) => match c.as_str() {
                " " | "k" | "K" => {
                    self.toggle_play();
                    Readout::Playback
                }
                "m" | "M" => {
                    self.adjust_volume(None);
                    tx.instant();
                    Readout::Volume
                }
                "," | "." => {
                    self.command(if c == "," {
                        "frame-back-step"
                    } else {
                        "frame-step"
                    });
                    Readout::Seek
                }
                "[" | "]" => {
                    self.rate(playback_rate + if c == "[" { -0.25 } else { 0.25 });
                    Readout::Speed
                }
                "l" => {
                    self.repeat(tx);
                    return true;
                }
                "L" => {
                    self.mark_loop(time);
                    self.player.flash(Readout::Loop, tx);
                    self.player.show_controls(tx);
                    return true;
                }
                _ if c.len() == 1 && c.as_bytes()[0].is_ascii_digit() => {
                    self.dismiss_resume();
                    self.command(&format!("seek {c}0 absolute-percent"));
                    Readout::Seek
                }
                _ if c.eq_ignore_ascii_case("j") => {
                    self.player.sub_hidden = false;
                    self.command("set sub-visibility yes");
                    self.command("cycle sub");
                    self.player.flash(Readout::SubTrack, tx);
                    return true;
                }
                _ if c.eq_ignore_ascii_case("v") => {
                    if !has_sub {
                        self.player.flash(Readout::SubTrack, tx);
                        return true;
                    }
                    self.player.sub_hidden = !self.player.sub_hidden;
                    self.command("cycle sub-visibility");
                    self.player.flash(Readout::SubVisibility, tx);
                    return true;
                }
                "#" => {
                    self.command("cycle audio");
                    self.player.flash(Readout::AudioTrack, tx);
                    return true;
                }
                _ if c.eq_ignore_ascii_case("z") || c.eq_ignore_ascii_case("x") => {
                    self.sync_sub(if c.eq_ignore_ascii_case("x") { 1 } else { -1 });
                    self.player.flash(Readout::SubtitleTime, tx);
                    return true;
                }
                _ => return false,
            },
            _ => return false,
        };
        let stepping = matches!(key, Key::Text(c) if c == "." || c == ",");
        if video && (!visible || stepping || matches!(feedback, Readout::Volume)) {
            self.player.flash(feedback, tx);
            return true;
        }
        self.player.show_controls(tx);
        true
    }
}

fn clock(seconds: f64) -> String {
    let n = seconds.max(0.) as u64;
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{:02}:{:02}", n / 60, n % 60)
    }
}

fn button(key: &str, label: &str) -> El {
    row()
        .key(key.to_owned())
        .label(label.to_owned())
        .role("button")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .help(label)
        .help_delay(0.5)
        .size(34., 34.)
        .center()
        .radius(7.)
        .hover(color("#ffffff17"))
        .press(color("#ffffff26"))
        .hover_motion(ease(0.09), ease(0.13))
        .press_scale(0.94)
        .press_motion(ease(0.065), ease(0.13))
}

fn focus_button(s: &State, t: &Theme, focus: bool) -> El {
    button(
        "viewer-focus",
        if focus {
            "Exit fullscreen (Esc)"
        } else {
            "Fullscreen (F)"
        },
    )
    .on_press(State::toggle_focus)
    .child(t.icon(
        if focus {
            &s.icons.minimize
        } else {
            &s.icons.maximize
        },
        17.,
        t.muted,
    ))
}

fn overlay_margin(height: f32) -> f32 {
    (height * 0.047).clamp(20., 44.).round()
}

fn overlay(w: f32, h: f32, width: f32, height: f32) -> El {
    hold_controls(floating(col()))
        .key("viewer-controls")
        .size(w, h)
        .absolute(
            ((width - w) / 2.).round(),
            height - h - overlay_margin(height),
        )
        .fill(color("#121319df"))
        .radius(if h > 60. { 14. } else { 12. })
        .shadow(6., 22., color("#00000050"))
        .border(1., color("#ffffff1a"))
        .center()
        .on_press(|_: &mut State| {})
}

// Only the actual controls should pin the HUD. Empty space between them
// can be used to play or pause, including along the top of the window.
fn hold_controls(control: El) -> El {
    control
        .on_hover_change(|s: &mut State, over, tx| {
            s.player.over_controls = over;
            s.player.show_controls(tx);
        })
        .on_focus_within_change(|s: &mut State, focused, tx| {
            let keyboard = focused && tx.focus_visible();
            if keyboard != s.player.keyboard_controls {
                s.player.keyboard_controls = keyboard;
                s.player.show_controls(tx);
            }
        })
}

const TRANSPORT_HEIGHT: f32 = 78.;
const RAIL_INSET: f32 = 6.;

pub(super) fn subtitle_position(h: f32) -> i32 {
    let clearance = TRANSPORT_HEIGHT + 14. + overlay_margin(h);
    ((1. - clearance / h.max(1.)) * 100.).clamp(65., 94.) as i32
}

fn transport_width(w: f32) -> f32 {
    (w * 0.52).round().clamp(468., 588.).min(w - 32.)
}

fn rail(w: f32, frac: f32, ink: Color, track: Color, playback: bool) -> El {
    let x = (w - 2. * RAIL_INSET) * frac.clamp(0., 1.);
    let thickness = 3.;
    let knob = if playback { 10. } else { 9. };
    let y = 13. - thickness / 2.;
    let bar = |width| {
        el().size(width, thickness)
            .absolute(RAIL_INSET, y)
            .radius(thickness / 2.)
    };
    let played = bar(x);
    el().size(w, 26.)
        .hover_group()
        .cursor(Cursor::Pointer)
        .child(bar(w - 2. * RAIL_INSET).fill(track))
        .child(played.fill(ink))
        .child(
            el().size(knob, knob)
                .radius(knob / 2.)
                .absolute(x + RAIL_INSET - knob / 2., 13. - knob / 2.)
                .fill(ink)
                .shadow(
                    if playback { 1. } else { 0. },
                    if playback { 5. } else { 0. },
                    color("#00000048"),
                )
                .group_scale(1.18)
                .group_motion(ease(0.12), ease(0.15)),
        )
}

fn volume_controls(s: &State, d: &Doc, t: &Theme) -> El {
    let ic = &s.icons;
    let audio = d.kind() == Kind::Audio;
    let gain = s.player.gain();
    let volume = row()
        .center_y()
        .gap(2.)
        .child(
            button(
                "viewer-mute",
                if gain == 0. { "Unmute (M)" } else { "Mute (M)" },
            )
            .size(30., 28.)
            .radius(7.)
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.adjust_volume(None);
                tx.instant();
            })
            .child(t.icon(
                if gain == 0. { &ic.volume_x } else { &ic.volume },
                18.,
                color("#ffffffdc"),
            )),
        )
        .child(
            rail(
                if audio { 82. } else { 74. },
                gain,
                color("#ffffffcc"),
                color("#ffffff22"),
                false,
            )
            .key("viewer-volume")
            .label("Playback volume")
            .role("slider")
            .range_value((gain * 100.) as f64, 0., 100.)
            .on_set_value(|s: &mut State, v, tx| {
                s.adjust_volume(Some(v as f32 / 100.));
                tx.instant();
            })
            .help(format!("{:.0}%", gain * 100.))
            .help_delay(0.25)
            .on_drag(|s: &mut State, drag: &mut Drag, tx| {
                tx.instant();
                if drag.phase == Phase::Down {
                    drag.data = s.player.volume;
                    drag.data_xy[0] = s.player.muted as u8 as f32;
                }
                if drag.cancelled() {
                    s.player.muted = drag.data_xy[0] != 0.;
                    s.player.volume = drag.data;
                    s.sync_audio_gain();
                } else {
                    s.adjust_volume(Some(seek_fraction(drag.x, drag.w, RAIL_INSET)));
                }
            }),
        );
    let volume = if !audio
        || d.available_tracks.iter().any(|tr| tr.subtitle)
        || d.available_tracks.iter().filter(|tr| !tr.subtitle).count() > 1
    {
        volume.child(el().w(4.)).child(
            button("viewer-tracks", "Audio and subtitles (J / #)")
                .size(34., 28.)
                .checked(s.player.tracks_open)
                .fill(if s.player.tracks_open {
                    color("#ffffff1e")
                } else {
                    Color::TRANSPARENT
                })
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.player.episodes_open = false;
                    s.player.tracks_open = !s.player.tracks_open;
                    tx.animated();
                })
                .child(t.label(
                    if audio { "♫" } else { "CC" },
                    13.,
                    600.,
                    if s.player.tracks_open {
                        t.accent
                    } else {
                        t.ink
                    },
                )),
        )
    } else {
        volume
    };
    volume
}

// Only the symbol changes identity. Keep the hit target, focus, and surrounding
// controls stationary when playback changes, including from a media key.
fn play_button(s: &State, t: &Theme, audio: bool) -> El {
    let playing = s.playing;
    let size = if audio { 54. } else { 40. };
    let symbol = t
        .icon(
            if playing {
                &s.icons.pause
            } else {
                &s.icons.play
            },
            if audio { 42. } else { 30. },
            color("#ffffff"),
        )
        .key(if playing { "pause" } else { "play" })
        .animated_changes()
        .transition(rune::Transition::asymmetric(
            rune::Transition::scale(0.8).combined(rune::Transition::opacity()),
            rune::Transition::identity(),
        ))
        .transition_motion(ease(0.15), ease(0.));
    button(
        "viewer-play",
        if playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        },
    )
    .size(size, size)
    .radius(size / 2.)
    .hover_scale(1.04)
    .hover_motion(ease(0.12), ease(0.15))
    .child(symbol)
    .on_press(State::toggle_play)
}

fn transport(s: &State, d: &Doc, t: &Theme, w: f32, fullscreen: bool) -> El {
    let ic = &s.icons;
    let wing = (w - 120.) / 2.;
    let volume = volume_controls(s, d, t).w(wing);
    let center = row()
        .center_y()
        .gap(6.)
        .child(
            button("viewer-back", "Back 5 seconds (←)")
                .size(34., 34.)
                .radius(17.)
                .on_press(|s: &mut State| s.skip(-5.))
                .child(t.icon(&ic.rewind, 23., color("#ffffffe6"))),
        )
        .child(play_button(s, t, false))
        .child(
            button("viewer-forward", "Forward 5 seconds (→)")
                .size(34., 34.)
                .radius(17.)
                .on_press(|s: &mut State| s.skip(5.))
                .child(t.icon(&ic.forward, 23., color("#ffffffe6"))),
        );

    let rate_active = d.playback_rate != 1.;
    let options = row()
        .w(wing)
        .center_y()
        .gap(2.)
        .child(el().grow(1.))
        .child(
            button(
                "viewer-rate",
                "Playback speed ([ / ]) · Shift-click slower · Right-click to reset",
            )
            .w(42.)
            .h(28.)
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
                13.,
                500.,
                if rate_active {
                    color("#fff5e9")
                } else {
                    color("#ffffffb0")
                },
            )),
        )
        .child(
            button("viewer-repeat", "Repeat (L)")
                .size(30., 28.)
                .radius(7.)
                .checked(d.data.loop_play)
                .fill(if d.data.loop_play {
                    color("#ffffff1e")
                } else {
                    Color::TRANSPARENT
                })
                .on_press(State::repeat)
                .child(t.icon(
                    &ic.repeat,
                    17.,
                    if d.data.loop_play {
                        color("#fff5e9")
                    } else {
                        color("#ffffffb0")
                    },
                )),
        )
        .child(focus_button(s, t, fullscreen).size(30., 28.).radius(7.));
    row()
        .w(w)
        .center_y()
        .child(volume)
        .child(center)
        .child(options)
}

fn seek_fraction(x: f32, width: f32, inset: f32) -> f32 {
    ((x - inset) / (width - 2. * inset).max(1.)).clamp(0., 1.)
}

// Moving up progressively reduces scrub speed. Integrate horizontal travel so
// entering or leaving fine control never displaces the playhead by itself.
fn scrub_x(drag: &mut Drag) -> f32 {
    if drag.phase == Phase::Down {
        drag.data_rect[0] = drag.x;
        drag.data_rect[1] = drag.x;
    }
    let x = scrub_position(
        drag.data_rect[1],
        drag.x - drag.data_rect[0],
        drag.dy,
        drag.w,
    );
    drag.data_rect[0] = drag.x;
    drag.data_rect[1] = x;
    x
}

// Clamp the accumulator, not just the rendered knob. Reversing direction
// after dragging off the end must immediately advance to an adjacent frame.
fn scrub_position(last: f32, dx: f32, dy: f32, width: f32) -> f32 {
    (last + scrub_delta(dx, dy)).clamp(RAIL_INSET, (width - RAIL_INSET).max(RAIL_INSET))
}

fn scrub_delta(dx: f32, dy: f32) -> f32 {
    // Ignore the first 24 points of vertical drift, then halve speed every 32.
    dx * 2_f32.powf(((dy + 24.) / 32.).clamp(-6., 0.))
}

fn valid_resume_time(d: &Doc) -> Option<f64> {
    let at = d.video.resume_at?;
    let dur = d.data.duration();
    if at < RESUME_MIN_SECS || (dur > 0. && at >= dur - RESUME_MIN_SECS) {
        return None;
    }
    Some(at)
}

fn resume_prompt(d: &Doc, t: &Theme, ic: &Icons, h: f32, controls_shown: bool) -> El {
    let Some(at) = valid_resume_time(d) else {
        return el().size(0., 0.);
    };
    let bottom = if controls_shown {
        TRANSPORT_HEIGHT + 24.
    } else {
        24.
    };
    let top = (h - bottom - 42.).max(16.);
    let doc_id = d.id;
    let stamp = clock(at);
    row()
        .key(format!("video-resume-prompt-{doc_id}"))
        .absolute(20., top)
        .h(42.)
        .pl(14.)
        .pr(6.)
        .gap(10.)
        .center_y()
        .radius(12.)
        .fill(color("#121319f0"))
        .border(1., color("#ffffff22"))
        .shadow(8., 28., color("#00000055"))
        .on_mount(move |s: &mut State, tx: &mut Tx| {
            let now = tx.clock();
            if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id)
                && d.video.resume_hide_at.is_none()
            {
                let deadline = now + RESUME_PROMPT_SECS;
                d.video.resume_hide_at = Some(deadline);
                tx.wake_at_key(HIDE_RESUME, deadline);
            }
            tx.live_only();
        })
        .child(el().size(6., 6.).radius(3.).fill(t.accent))
        .child(t.label(format!("Last left at {stamp}"), 13., 500., color("#f5f5f7")))
        .child(
            row()
                .key("video-resume-btn")
                .role("button")
                .label(format!("Resume at {stamp}"))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.)
                .px(11.)
                .center()
                .radius(7.)
                .fill(t.accent)
                .hover(color("#85a8ff"))
                .press_scale(0.96)
                .press_motion(ease(0.08), ease(0.14))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) {
                        d.time = at;
                        d.video.resume_dismissed = true;
                        d.video.resume_hide_at = None;
                    }
                    s.command(&format!("seek {at:.4} absolute+exact"));
                    s.player.flash(Readout::Seek, tx);
                    tx.cancel_wake(HIDE_RESUME);
                    tx.animated();
                })
                .child(t.label("Resume", 12.5, 600., t.action_ink)),
        )
        .child(
            t.icon_btn("video-resume-dismiss", "Dismiss", &ic.x, false)
                .size(26., 26.)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(d) = s.doc_mut().filter(|d| d.id == doc_id) {
                        d.video.resume_dismissed = true;
                        d.video.resume_hide_at = None;
                    }
                    tx.cancel_wake(HIDE_RESUME);
                    tx.animated();
                }),
        )
}

fn seek(mut surface: El, s: &State, d: &Doc, t: &Theme, width: f32) -> El {
    let span = d.data.duration();
    let video = d.kind() == Kind::Video;
    let inset = if video { RAIL_INSET } else { 0. };
    if video {
        surface = surface
            .role("slider")
            .range_value(d.time, 0., span)
            .a11y_value(clock(d.time))
            .on_set_value(move |s: &mut State, v, _| {
                s.command(&format!("seek {:.4} absolute+exact", v.clamp(0., span)));
            });
    }
    if span > 0. {
        let x_at = |at: f64| inset + (width - 2. * inset) * (at / span).clamp(0., 1.) as f32;
        if video {
            for (at, _) in &d.data.info.chapters {
                if *at > 0. && *at < span {
                    surface = surface.child(
                        el().size(1., 8.)
                            .absolute(x_at(*at).round(), 9.)
                            .fill(color("#ffffff99"))
                            .inert(),
                    );
                }
            }
        }
        if video && let Some(at) = valid_resume_time(d) {
            let rx = x_at(at).round();
            surface = surface.child(
                el().key("seek-last-left")
                    .size(3., 12.)
                    .radius(1.5)
                    .absolute(rx - 1.5, 7.)
                    .fill(t.accent)
                    .border(0.5, color("#00000070"))
                    .help(format!("Last left at {}", clock(at)))
                    .inert(),
            );
        }
        let mark = |at: f64| {
            let x = x_at(at);
            el().size(2., 12.)
                .radius(1.)
                .absolute(x.round() - 1., 7.)
                .fill(t.accent)
        };
        surface = match s.player.marks {
            Loop::Off => surface,
            Loop::Start(a) => surface.child(mark(a)),
            Loop::Range(a, b) => {
                let x0 = x_at(a.min(b)).round();
                let x1 = x_at(a.max(b)).round();
                let band_h = if video { 6. } else { 26. };
                let band_y = if video { 10. } else { 0. };
                surface
                    .child(
                        el().size((x1 - x0).max(2.), band_h)
                            .radius(2.)
                            .absolute(x0, band_y)
                            .fill(Color { a: 0.28, ..t.accent }),
                    )
                    .child(mark(a))
                    .child(mark(b))
            }
        };
    }
    let preview = if d.scrubbing {
        Some(fraction(d))
    } else {
        s.player.seek_hover
    };
    if let Some(f) = preview {
        let x = inset + (width - inset * 2.) * f;
        let time = if d.scrubbing { d.time } else { span * f as f64 };
        let mut tag_w = if span >= 3600. { 84. } else { 60. };
        let mut stamp = if video {
            precise_clock(time)
        } else {
            music_view::song_time(time)
        };
        if video {
            tag_w += 20.;
            if let Some(at) = valid_resume_time(d)
                && ((x - x_at_val(inset, width, span, at)).abs() <= 7.)
            {
                tag_w += 72.;
                stamp += "   Last left";
            } else if s.player.fine_seek {
                tag_w += 72.;
                stamp += "   Fine seek";
            }
            let chapters = &d.data.info.chapters;
            if let Some((_, title)) =
                chapters[..chapters.partition_point(|(at, _)| *at <= time)].last()
            {
                stamp.push_str("  ·  ");
                stamp.push_str(title);
                tag_w = (tag_w + 24. + title.chars().count() as f32 * 7.5).min(width.min(360.));
            }
        }
        if !d.scrubbing && (f - fraction(d)).abs() * (width - 2. * inset) > 7. {
            surface = surface.child(
                el().key("seek-marker")
                    .size(2., 14.)
                    .absolute(x - 1., 6.)
                    .radius(1.)
                    .fill(t.ink),
            );
        }
        surface = surface.child(
            row()
                .key("seek-time")
                .absolute(
                    (x - tag_w / 2.).round().clamp(0., (width - tag_w).max(0.)),
                    if video { -80. } else { -32. },
                )
                .size(tag_w, 26.)
                .center()
                .radius(7.)
                .transition(rune::Transition::opacity())
                .transition_motion(ease(0.1), ease(0.08))
                .fill(color("#111322f5"))
                .border(1., color("#fff0dc26"))
                .child(
                    t.number(stamp, color("#ffffff"))
                        .max_w(tag_w - 12.)
                        .truncate_fade(),
                ),
        );
    }
    surface
        .key("viewer-seek")
        .label("Seek")
        .cursor(Cursor::Pointer)
        .on_hover_change(|s: &mut State, over, _| {
            if !over {
                s.player.seek_hover = None;
            }
        })
        .on_pointer_move_local(move |s: &mut State, e, _| {
            s.player.seek_hover = Some(seek_fraction(e.x, e.w, inset));
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, tx| {
            tx.instant();
            s.scrub(drag, span, video);
            if !s.doc().is_some_and(|d| d.scrubbing) {
                s.player.show_controls(tx);
            }
        })
}

fn x_at_val(inset: f32, width: f32, span: f64, at: f64) -> f32 {
    inset + (width - 2. * inset) * (at / span.max(0.001)).clamp(0., 1.) as f32
}

fn fraction(d: &Doc) -> f32 {
    (d.time / d.data.duration().max(0.001)).clamp(0., 1.) as f32
}

fn precise_clock(time: f64) -> String {
    let ticks = (time.max(0.) * 100.).round() as u64;
    format!("{}.{:02}", clock((ticks / 100) as f64), ticks % 100)
}

fn split_track_title(title: &str) -> (&str, &str) {
    title
        .rsplit_once("  ·  ")
        .filter(|(_, codec)| {
            codec.len() <= 8
                && codec
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
        .unwrap_or((title, ""))
}

fn track_label(d: &Doc, subtitle: bool) -> String {
    let current = &d.tracks[subtitle as usize];
    if subtitle && current == "no" {
        return "Subtitles off".into();
    }
    if let Some(tr) = d
        .available_tracks
        .iter()
        .find(|tr| tr.subtitle == subtitle && tr.id.to_string() == *current)
    {
        let (name, _) = split_track_title(&tr.title);
        let kind = if subtitle { "Subtitles" } else { "Audio" };
        format!("{kind}: {name}")
    } else if subtitle {
        if d.available_tracks.iter().any(|tr| tr.subtitle) {
            "Subtitles off".into()
        } else {
            "No subtitles".into()
        }
    } else {
        "No audio track".into()
    }
}

fn readout(s: &State, d: &Doc, t: &Theme, kind: Readout, width: f32, height: f32) -> El {
    let ic = &s.icons;
    let gain = s.player.gain();
    let (icon, text) = match kind {
        Readout::Playback if s.playing => (Some(&ic.play), "Playing".into()),
        Readout::Playback => (Some(&ic.pause), "Paused".into()),
        Readout::Volume if gain == 0. => (Some(&ic.volume_x), "Muted".into()),
        Readout::Volume => (Some(&ic.volume), format!("{:.0}%", gain * 100.)),
        Readout::Speed => (None, format!("{}×", d.playback_rate)),
        Readout::SubtitleTime => (
            None,
            format!("Subtitles  {:+.1} s", d.video.delay as f32 / 10.),
        ),
        Readout::Repeat => (Some(&ic.repeat), s.repeat_mode(d).label().into()),
        Readout::Backdrop => (None, s.player.backdrop.label().into()),
        Readout::Seek => (
            None,
            format!(
                "{}   /   {}",
                precise_clock(d.time),
                clock(d.data.duration())
            ),
        ),
        Readout::Loop => (
            Some(&ic.repeat),
            match s.player.marks {
                Loop::Off => "Loop cleared".into(),
                Loop::Start(a) => format!("A   {}   Shift+L for B", precise_clock(a)),
                Loop::Range(a, b) => format!("{}  –  {}", precise_clock(a), precise_clock(b)),
            },
        ),
        Readout::AudioTrack => (None, track_label(d, false)),
        Readout::SubTrack => (None, track_label(d, true)),
        Readout::SubVisibility => (
            None,
            if !d.available_tracks.iter().any(|tr| tr.subtitle) {
                "No subtitles".into()
            } else if s.player.sub_hidden || d.tracks[1] == "no" {
                "Subtitles off".into()
            } else {
                track_label(d, true)
            },
        ),
        Readout::Shuffle => (
            Some(&ic.shuffle),
            if s.shuffle.is_some() {
                "Shuffle on"
            } else {
                "Shuffle off"
            }
            .into(),
        ),
        Readout::Waveform => (
            Some(&ic.audio_lines),
            if s.player.waveform {
                "Waveform on"
            } else {
                "Waveform off"
            }
            .into(),
        ),
    };
    let mut label = row()
        .h(32.)
        .center()
        .px(12.)
        .gap(7.)
        .radius(9.)
        .fill(color("#121319e6"));
    if let Some(icon) = icon {
        label = label.child(t.icon(icon, 16., t.ink));
    }
    // Keep the readout in the letterbox when the whole label can fit.
    let bar = match d.preview.as_ref() {
        Some((_, w, h, _)) if d.kind() == Kind::Video && *w > 0. => (height - width * h / w) / 2.,
        _ => 0.,
    };
    let top = if d.kind() == Kind::Audio {
        48.
    } else if bar >= 38. {
        ((bar - 32.) / 2.).round().min(20.)
    } else {
        20.
    };
    row()
        .key("playback-readout")
        .w(width)
        .center()
        .absolute(0., top)
        .transition(rune::Transition::opacity())
        .transition_motion(ease(0.08), ease(0.14))
        .child(label.child(t.number(text, t.ink)))
}

fn live(t: &Theme, width: f32, height: f32, time: f64) -> El {
    row()
        .size(width, height)
        .gap(8.)
        .center()
        .child(el().size(7., 7.).radius(4.).fill(t.bad))
        .child(t.label("Live", 13., 500., t.ink))
        .child(t.number(clock(time), t.muted))
}

fn video(s: &State, d: &Doc, t: &Theme, w: f32, h: f32, show: bool, fullscreen: bool) -> El {
    let mut canvas = el()
        .key("video-player")
        .size(w, h)
        .center()
        .fill(color("#000000"))
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.player.show_controls(tx);
            s.toggle_play();
        })
        .on_double_press(State::toggle_focus)
        .on_wheel(|s: &mut State, e: rune::WheelEvent, tx| {
            if e.dx.abs() > e.dy.abs() && e.dx != 0. {
                let secs = if e.notch {
                    -e.dx.signum() as f64 * 5.
                } else {
                    (-e.dx as f64 / 20.).clamp(-30., 30.)
                };
                s.skip(secs);
                s.player.flash(Readout::Seek, tx);
                return true;
            }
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
    if let Some((px, ..)) = &d.preview {
        canvas = canvas.child(el().size(w, h).pixels_fit(px, SurfaceFit::Fit));
    }
    if d.video.buffering {
        let width = if d.video.torrent.is_some() {
            340.
        } else {
            124.
        };
        canvas = canvas.child(
            row()
                .absolute((w - width) / 2., h / 2. - 19.)
                .size(width, 38.)
                .center()
                .fill(color("#121319ea"))
                .radius(12.)
                .child(t.label(d.video.status(), 14., 500., t.ink)),
        );
    }
    if show {
        if d.video.items.len() > 1 && !s.player.tracks_open {
            canvas = canvas.child(episodes::header(s, d, t));
        }
        let width = transport_width(w) - 32.;
        let dur = d.data.duration();
        let clock_w = if dur >= 3600. { 72. } else { 48. };
        let rail_w = width - 2. * clock_w - 8.;
        let line = row()
            .w(width)
            .center_y()
            .gap(4.)
            .child(
                button("viewer-start", "Go to beginning (Home)")
                    .size(clock_w, 28.)
                    .on_press(|s: &mut State| {
                        s.dismiss_resume();
                        s.command("seek 0 absolute+exact");
                    })
                    .child(t.number(clock(d.time), t.ink)),
            )
            .child(seek(
                rail(
                    rail_w,
                    fraction(d),
                    color("#fffffff2"),
                    color("#ffffff45"),
                    true,
                ),
                s,
                d,
                t,
                rail_w,
            ))
            .child(
                button(
                    "viewer-duration",
                    if s.player.remaining {
                        "Show duration"
                    } else {
                        "Show remaining time"
                    },
                )
                .size(clock_w, 28.)
                .on_press(|s: &mut State| s.player.remaining = !s.player.remaining)
                .child(t.number(
                    if s.player.remaining {
                        format!("−{}", clock((dur - d.time).ceil()))
                    } else {
                        clock(dur)
                    },
                    t.muted,
                )),
            );
        let line = if d.video.remote() && dur <= 0. {
            live(t, width, 28., d.time)
        } else {
            line
        };
        let generation = s.generation;
        let pos = subtitle_position(h);
        // The transport can mount before mpv starts. Wait for the track list
        // before applying clearance, including for newly attached sidecars.
        if d.available_tracks.iter().any(|track| track.subtitle) {
            canvas = canvas.child(
                el().key(format!("subtitle-clearance-{generation}"))
                    .absolute(0., 0.)
                    .size(1., h)
                    .on_layout_tx(move |s: &mut State, _, tx| {
                        tx.live_only();
                        if s.generation == generation {
                            s.command(&format!("set sub-pos {pos}"));
                        }
                    })
                    .on_unmount(move |s: &mut State, _| {
                        if s.generation == generation {
                            s.command("set sub-pos 100");
                        }
                    }),
            );
        }
        canvas = canvas.child(
            overlay(width + 32., TRANSPORT_HEIGHT, w, h)
                .key(format!("transport-{generation}"))
                .child(transport(s, d, t, width, fullscreen))
                .child(line),
        );
    }
    canvas
}

pub(super) fn stage(
    s: &State,
    d: &Doc,
    width: f32,
    h: f32,
    fullscreen: bool,
    device_scale: f32,
) -> El {
    let show = s.player.controls_visible(d)
        || (show_open(s, fullscreen) && s.tab_menu.as_ref().is_some_and(|m| m.target().is_none()));
    let dark = Theme::new(false, width);
    let mut canvas = match d.kind() {
        Kind::Audio => music_view::player(s, d, &dark, width, h, fullscreen),
        Kind::Video => video(s, d, &dark, width, h, show, fullscreen),
        Kind::Image => image_view::view(s, d, &dark, [width, h], device_scale, show, fullscreen),
        _ => unreachable!(),
    };
    // Audio controls never disappear. Pointer motion there needn't schedule
    // timers or invalidate the player while a song is playing.
    if d.kind() != Kind::Audio {
        canvas = canvas
            .on_mount(|s: &mut State, tx| s.player.show_controls(tx))
            .on_pointer_move_local(|s: &mut State, _, tx| {
                let visible = s.player.hide_at.is_some();
                s.player.keyboard_controls = false;
                s.player.show_controls(tx);
                if visible {
                    tx.live_only();
                } else {
                    tx.animated();
                }
            });
        if show && show_open(s, fullscreen) {
            canvas = canvas.child(
                hold_controls(row().key("media-open"))
                    .size(32., 32.)
                    .absolute(width - 48., 14.)
                    .radius(9.)
                    .fill(color("#111216bb"))
                    .transition(rune::Transition::opacity())
                    .transition_motion(ease(0.12), ease(0.12))
                    .child(open_button(s, &dark)),
            );
        }
    }
    if d.kind() == Kind::Video && !d.video.resume_dismissed && valid_resume_time(d).is_some() {
        canvas = canvas.child(resume_prompt(d, &dark, &s.icons, h, show));
    }
    if let Some((kind, _)) = s.player.readout {
        canvas = canvas.child(readout(s, d, &dark, kind, width, h));
    }
    if s.player.episodes_open && d.video.items.len() > 1 {
        canvas = canvas.child(episodes::panel(s, d, &dark, width, h));
    }
    if s.player.tracks_open {
        canvas = canvas.child(tracks(&s.icons, d, &dark, width, h));
    }
    canvas
}

fn show_open(s: &State, fullscreen: bool) -> bool {
    !fullscreen && s.docs.len() == 1
}

mod shortcuts;
pub(super) use shortcuts::dialog as shortcuts;

fn tracks(ic: &Icons, d: &Doc, t: &Theme, w: f32, h: f32) -> El {
    // Fit two language pairs at minimum size. A long list should scroll
    // independently, keeping the controls below it within reach.
    let video = d.kind() == Kind::Video;
    let compact = w < 840. || h < 520.;
    let width = if compact { 252. } else { 292. };
    let row_h = if compact { 30. } else { 34. };
    let heading_h = if compact { 24. } else { 30. };
    let gap = if compact { 1. } else { 2. };
    let pad = if compact { 8. } else { 10. };
    let mut needed = 0.;
    let mut list = col().w_full().gap(gap);
    for subtitle in [false, true] {
        let mut options = d
            .available_tracks
            .iter()
            .filter(|tr| tr.subtitle == subtitle)
            .map(|tr| (tr.id.to_string(), tr.title.clone()))
            .collect::<Vec<_>>();
        if options.is_empty() {
            continue;
        }
        if subtitle {
            options.insert(0, ("no".into(), "Off".into()));
        }
        needed += heading_h + gap + options.len() as f32 * (row_h + gap);
        list = list.child(
            t.label(
                if subtitle { "Subtitles" } else { "Audio" },
                13.,
                600.,
                t.soft,
            )
            .h(heading_h)
            .py((heading_h - 18.) * 0.5)
            .px(8.),
        );
        for (id, title) in options {
            let selected = d.tracks[subtitle as usize] == id;
            let prop = if subtitle { "sid" } else { "aid" };
            // Keep the language readable and line up the short codec suffixes.
            let (name, codec) = split_track_title(&title);
            let mut option = row().center_y().gap(8.).child(
                t.label(
                    name,
                    14.,
                    if selected { 500. } else { 400. },
                    if selected { t.ink } else { t.muted },
                )
                .grow(1.)
                .truncate_middle(),
            );
            if !codec.is_empty() {
                option = option.child(t.label(codec, 12., 500., t.soft));
            }
            let tick = t
                .icon(&ic.check, 15., t.ink)
                .opacity(if selected { 1. } else { 0. });
            list = list.child(
                option
                    .key(format!("track-{prop}-{id}"))
                    .help(title.clone())
                    .help_delay(0.55)
                    .role("button")
                    .label(title.clone())
                    .focusable(true)
                    .checked(selected)
                    .center_y()
                    .w_full()
                    .h(row_h)
                    .px(8.)
                    .cursor(Cursor::Pointer)
                    .radius(6.)
                    .fill(if selected {
                        t.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(t.hover)
                    .press(t.field)
                    .press_scale(0.98)
                    .press_motion(ease(0.09), ease(0.16))
                    .on_press(move |s: &mut State| {
                        if subtitle {
                            if id == "no" {
                                if let Some(d) = s.doc_mut() {
                                    d.video.languages[1] = "no".into();
                                }
                            } else if s.player.sub_hidden {
                                s.player.sub_hidden = false;
                                s.command("set sub-visibility yes");
                            }
                        }
                        s.command(&format!("set {prop} {id}"));
                    })
                    .child(tick),
            );
        }
    }
    let mut footer = col().key("track-actions").w_full();
    let mut footer_h = 0.;
    if video {
        let action_h = if compact { 32. } else { 38. };
        if needed > 0. {
            footer_h += 9.;
            footer = footer
                .child(el().h(4.))
                .child(el().w_full().h(1.).fill(color("#ffffff1c")))
                .child(el().h(4.));
        }
        footer_h += action_h;
        footer = footer.child(
            row()
                .w_full()
                .h(action_h)
                .center_y()
                .gap(7.)
                .px(8.)
                .radius(6.)
                .hover(t.hover)
                .cursor(Cursor::Pointer)
                .key("add-subtitle")
                .role("button")
                .focusable(true)
                .label("Add subtitle file")
                .child(t.icon(&ic.plus, 15., t.ink))
                .child(t.label("Add subtitle file", 14., 500., t.ink))
                .on_press(choose_subtitle),
        );
        if d.available_tracks.iter().any(|tr| tr.subtitle) {
            footer_h += action_h;
            footer = footer.child(
                row()
                    .w_full()
                    .h(action_h)
                    .center_y()
                    .pl(8.)
                    .child(t.label("Subtitle timing", 13., 500., t.muted))
                    .child(el().grow(1.))
                    .child(
                        button("sub-earlier", "Earlier 0.1 s (Z) · Shift-click 1.0 s")
                            .size(28., 28.)
                            .child(t.icon(&ic.minus, 14., t.ink))
                            .on_press(|s: &mut State| s.sync_sub(-1))
                            .on_press_with(rune::Mods::SHIFT, |s: &mut State| s.sync_sub(-10)),
                    )
                    .child(
                        button("sub-reset", "Reset timing")
                            .size(66., 28.)
                            .child(t.number(
                                if d.video.delay == 0 {
                                    "0.0 s".to_owned()
                                } else {
                                    format!("{:+.1} s", d.video.delay as f32 / 10.)
                                },
                                t.ink,
                            ))
                            .on_press(|s: &mut State| s.sync_sub(0)),
                    )
                    .child(
                        button("sub-later", "Later 0.1 s (X) · Shift-click 1.0 s")
                            .size(28., 28.)
                            .child(t.icon(&ic.plus, 14., t.ink))
                            .on_press(|s: &mut State| s.sync_sub(1))
                            .on_press_with(rune::Mods::SHIFT, |s: &mut State| s.sync_sub(10)),
                    ),
            );
        }
    }
    let bottom = if video {
        TRANSPORT_HEIGHT + overlay_margin(h) + 8.
    } else {
        52.
    };
    // Align the menu with the left end of the transport, directly above CC.
    // Audio keeps its track selector in the top-left corner.
    let left = if video {
        ((w - transport_width(w)) / 2.).round()
    } else {
        16.
    };
    let fixed = footer_h + 2. * pad;
    let list_h = (h - bottom - 16. - fixed).max(0.).min(needed);
    let height = list_h + fixed;
    let mut panel = col().key("tracks-panel");
    if list_h > 0. {
        panel = panel.child(
            list.h(list_h)
                .clip_rounded(0.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(6.),
        );
    }
    if video {
        panel = panel.child(footer.h(footer_h));
    }
    el().key("track-picker").size(w, h).absolute(0., 0.).child(
        floating(panel)
            .modal(true, |s: &mut State| s.player.tracks_open = false)
            .label("Audio and subtitles")
            .focus_return("viewer-tracks")
            .origin(0.5, if video { 1. } else { 0. })
            .size(width, height)
            .absolute(left, if video { h - height - bottom } else { bottom })
            .padding(pad)
            .radius(14.)
            .shadow(10., 28., color("#00000060"))
            .fill(color("#121319f7"))
            .border(1., color("#ffffff1c")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeat_cycle_respects_queue_size() {
        use Repeat::*;
        assert_eq!(
            [Off, Queue, Track].map(|m| m.next(true)),
            [Queue, Track, Off]
        );
        assert_eq!([Off, Track].map(|m| m.next(false)), [Track, Off]);
    }

    #[test]
    fn open_button_does_not_compete_with_tabs_or_fullscreen() {
        let mut s = State::new();
        s.docs
            .push(State::make_doc(1, None, "one".into(), Kind::Audio));
        assert!(show_open(&s, false));
        assert!(!show_open(&s, true));
        s.docs
            .push(State::make_doc(2, None, "two".into(), Kind::Video));
        assert!(!show_open(&s, false));
        assert!(!show_open(&s, true));
    }

    #[test]
    fn scrub_reverses_immediately_after_overshooting_either_end() {
        let end = scrub_position(230., 500., 0., 300.);
        assert_eq!(end, 294.);
        assert_eq!(scrub_position(end, -4., -56., 300.), 292.);
        let start = scrub_position(end, -1000., 0., 300.);
        assert_eq!(scrub_position(start, 1., 0., 300.), 7.);
    }

    #[test]
    fn marks_order_backwards_and_never_start_a_zero_length_loop() {
        let a = Loop::Off.next(6.);
        assert_eq!(a.next(6.), Loop::Off);
        assert_eq!(a.next(2.), Loop::Range(2., 6.));
        assert_eq!(a.next(2.).next(4.), Loop::Off);
    }

    #[test]
    fn precision_rounds_across_minute_and_hour_boundaries() {
        assert_eq!(precise_clock(59.999), "01:00.00");
        assert_eq!(precise_clock(3599.999), "1:00:00.00");
        assert_eq!(precise_clock(4.1), "00:04.10");
    }

    #[test]
    fn fine_seeking_only_scales_horizontal_travel() {
        assert_eq!(scrub_delta(32., -24.), 32.);
        assert_eq!(scrub_delta(32., -56.), 16.);
        assert_eq!(scrub_delta(-32., -120.), -4.);
        assert_eq!(scrub_delta(0., -160.), 0.);
        assert_eq!(scrub_delta(32., 50.), 32.);
    }

    #[test]
    fn seeking_matches_the_drawn_track_and_clamps_outside_drags() {
        for inset in [0., RAIL_INSET] {
            assert_eq!(seek_fraction(inset, 390., inset), 0.);
            assert_eq!(seek_fraction(195., 390., inset), 0.5);
            assert_eq!(seek_fraction(390. - inset, 390., inset), 1.);
            assert_eq!(seek_fraction(-40., 390., inset), 0.);
            assert_eq!(seek_fraction(400., 390., inset), 1.);
        }
    }
}
