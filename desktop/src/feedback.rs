// Short-lived confirmations share one timer and never steal keyboard focus.
use super::*;

const NOTICE: rune::WakeKey = rune::WakeKey::new(4);

#[derive(Clone, Copy, PartialEq)]
enum FeedbackKind {
    Confirmation,
    Reopen,
    Zoom,
}

pub(super) struct Feedback {
    label: String,
    kind: FeedbackKind,
    duration: f64,
    until: Option<f64>,
}

impl Feedback {
    pub(super) fn group(count: usize) -> Self {
        Self {
            label: format!("{count} tabs closed"),
            kind: FeedbackKind::Reopen,
            duration: 4.,
            until: None,
        }
    }
}

pub(super) fn copied(s: &mut State, label: &str, tx: &mut Tx) {
    s.feedback = Some(Feedback {
        label: label.into(),
        kind: FeedbackKind::Confirmation,
        duration: 1.4,
        until: None,
    });
    arm(s, tx);
}

pub(super) fn toast(s: &mut State, label: impl Into<String>, tx: &mut Tx) {
    s.feedback = Some(Feedback {
        label: label.into(),
        kind: FeedbackKind::Confirmation,
        duration: 2.6,
        until: None,
    });
    arm(s, tx);
}

pub(super) fn text_zoom(s: &mut State, tx: &mut Tx) {
    if s.font_scale == 1. {
        if s.feedback
            .as_ref()
            .is_some_and(|note| note.kind == FeedbackKind::Zoom)
        {
            s.feedback = None;
        }
        return;
    }
    s.feedback = Some(Feedback {
        label: format!("{:.0}%", s.font_scale * 100.),
        kind: FeedbackKind::Zoom,
        duration: 0.95,
        until: None,
    });
    arm(s, tx);
}

pub(super) fn arm(s: &mut State, tx: &mut Tx) {
    if let Some(note) = s.feedback.as_mut().filter(|note| note.until.is_none()) {
        let until = tx.clock() + note.duration;
        note.until = Some(until);
        tx.wake_at_key(NOTICE, until);
        tx.animated();
    }
}

pub(super) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.feedback
        .as_ref()
        .and_then(|f| f.until)
        .is_some_and(|until| now >= until)
    {
        s.feedback = None;
        tx.animated();
        return true;
    }
    false
}

pub(super) fn view(s: &State, t: &Theme, w: f32, bottom: f32) -> Option<El> {
    let note = s.feedback.as_ref()?;
    if !s.message.is_empty() || s.pending_close.is_some() {
        return None;
    }
    let pr = if note.kind == FeedbackKind::Reopen {
        5.
    } else {
        12.
    };
    let text_style = if note.kind == FeedbackKind::Zoom {
        ui::sans(13., 500.).features("'tnum' 1")
    } else {
        ui::sans(13., 500.)
    };
    let mut est_w = 12. + pr + ui::measure_text(&note.label, text_style).ceil() + 2.;
    if note.kind == FeedbackKind::Confirmation {
        est_w += 15. + 8.;
    }
    if note.kind == FeedbackKind::Reopen {
        est_w += 8. + ui::measure_text("Reopen", ui::sans(13., 600.)).ceil() + 18. + 2.;
    }
    let card_w = est_w.min((w - 32.).max(80.));
    let mut row = row()
        .key("quick-feedback")
        .absolute((w - card_w - 16.).max(16.), bottom - 38.)
        .size(card_w, 38.)
        .pl(12.)
        .pr(pr)
        .gap(8.)
        .center_y()
        .radius(10.)
        .clip_rounded(10.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(6., 20., t.paper_shadow)
        .origin(1., 1.)
        .transition(rune::Transition::opacity())
        .transition_motion(ui::ease(0.14), ui::ease(0.12))
        .animated_changes()
        .frame_motion(ui::ease(0.18));
    if note.kind == FeedbackKind::Confirmation {
        row = row.child(t.icon(&s.icons.check, 15., t.good));
    }
    row = row.child(if note.kind == FeedbackKind::Zoom {
        t.number(&note.label, t.ink)
    } else {
        t.label(&note.label, 13., 500., t.ink)
    });
    if note.kind == FeedbackKind::Reopen {
        row = row.child(
            el().key("reopen-group")
                .role("button")
                .label("Reopen closed tabs")
                .help("Reopen closed tabs (Ctrl+Shift+T)")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .px(9.)
                .h(28.)
                .center()
                .radius(6.)
                .hover(t.hover)
                .child(t.label("Reopen", 13., 600., t.accent))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.reopen_tab();
                    s.reveal(tx)
                }),
        );
    }
    Some(row)
}
