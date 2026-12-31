// Short-lived confirmations share one timer and never steal keyboard focus.
use super::*;

const NOTICE: rune::WakeKey = rune::WakeKey::new(4);

pub(super) struct Feedback {
    label: String,
    reopen: bool,
    until: Option<f64>,
}

impl Feedback {
    pub(super) fn group(count: usize) -> Self {
        Self {
            label: format!("{count} tabs closed"),
            reopen: true,
            until: None,
        }
    }
}

pub(super) fn copied(s: &mut State, label: &str, tx: &mut Tx) {
    s.feedback = Some(Feedback {
        label: label.into(),
        reopen: false,
        until: None,
    });
    arm(s, tx);
}

pub(super) fn arm(s: &mut State, tx: &mut Tx) {
    if let Some(note) = s.feedback.as_mut().filter(|note| note.until.is_none()) {
        let until = tx.clock() + if note.reopen { 4. } else { 1.4 };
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

pub(super) fn view(s: &State, t: &Theme, h: f32) -> Option<El> {
    let note = s.feedback.as_ref()?;
    if !s.message.is_empty() || s.pending_close.is_some() {
        return None;
    }
    let mut row = ui::floating(row())
        .key("quick-feedback")
        .absolute(16., h - 54.)
        .h(38.)
        .pl(12.)
        .pr(if note.reopen { 5. } else { 12. })
        .gap(8.)
        .center_y()
        .radius(10.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(6., 20., t.paper_shadow);
    if !note.reopen {
        row = row.child(t.icon(&s.icons.check, 15., t.good));
    }
    row = row.child(t.label(&note.label, 13., 500., t.ink));
    if note.reopen {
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
