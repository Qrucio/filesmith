use super::*;

pub struct Form {
    input: TextEdit,
    error: Option<&'static str>,
    local: Option<PathBuf>,
}
impl Form {
    pub fn new(text: &str, local: Option<PathBuf>) -> Self {
        Self {
            input: TextEdit::new(text),
            error: None,
            local,
        }
    }
}
pub(crate) fn show(s: &mut State, tx: &mut Tx) {
    s.player.episodes_open = false;
    s.player.tracks_open = false;
    s.stream_form = Some(Form::new("", None));
    tx.focus("stream-input", false);
    tx.animated();
}
pub(crate) fn submit(s: &mut State, tx: &mut Tx) {
    let Some(f) = s.stream_form.as_mut() else {
        return;
    };
    let (source, label, torrent) = if let Some(path) = &f.local {
        (
            path.to_string_lossy().into_owned(),
            file_stem_of(path),
            true,
        )
    } else {
        match parse(&f.input.text) {
            Ok(u) => (u.to_string(), title(&u), is_torrent(&u)),
            Err(e) => {
                f.error = Some(e);
                tx.focus("stream-input", false);
                return;
            }
        }
    };
    s.stream_form = None;
    s.play_link(source, label, torrent);
    s.reveal(tx);
}
pub(crate) fn dialog(s: &State, t: &Theme, w: f32, h: f32) -> El {
    let f = s.stream_form.as_ref().unwrap();
    let torrent = f.local.is_some() || parse(&f.input.text).is_ok_and(|u| is_torrent(&u));
    let width = (w - 72.).min(510.);
    let input = if let Some(p) = &f.local {
        t.label(
            p.file_name().unwrap_or_default().to_string_lossy(),
            15.,
            500.,
            t.ink,
        )
        .w(width - 76.)
        .truncate_middle()
    } else {
        text_input(&f.input, ui::sans(15., 400.).lh(22.))
            .key("stream-input")
            .label("Media address")
            .single_line()
            .grow(1.)
            .h(38.)
            .py(8.)
            .color(t.ink)
            .placeholder("Paste a media URL or magnet link", t.soft)
            .on_edit_opt(|s: &mut State| s.stream_form.as_mut().map(|v| &mut v.input))
            .on_input_change(|s: &mut State, _| {
                if let Some(f) = &mut s.stream_form {
                    f.error = None
                }
            })
            .on_submit(submit)
    };
    let hint = f.error.unwrap_or(if torrent {
        "Peers can see your IP address. Files are cached until you close this tab."
    } else {
        "Direct video, HLS, RTSP or BitTorrent. Links aren’t saved in FileSmith."
    });
    let panel = ui::floating(col().key("stream-dialog"))
        .modal(true, |s: &mut State| s.stream_form = None)
        .w(width)
        .padding(22.)
        .gap(15.)
        .radius(15.)
        .fill(if t.light {
            color("#fafafc")
        } else {
            color("#121319")
        })
        .border(1., t.edge)
        .shadow(12., 36., color("#00000060"))
        .child(
            row()
                .center_y()
                .w_full()
                .child(t.label(
                    if torrent {
                        "Stream torrent"
                    } else {
                        "Open stream"
                    },
                    19.,
                    600.,
                    t.ink,
                ))
                .child(el().grow(1.))
                .child(
                    t.icon_btn("stream-close", "Close (Esc)", &s.icons.x, false)
                        .on_press(|s: &mut State| s.stream_form = None),
                ),
        )
        .child(
            col()
                .gap(9.)
                .child({
                    let mut field = row()
                        .w_full()
                        .h(44.)
                        .center_y()
                        .gap(6.)
                        .pl(12.)
                        .pr(if f.local.is_some() { 12. } else { 6. })
                        .radius(8.)
                        .fill(t.field)
                        .border(1., t.edge)
                        .child(input);
                    if f.local.is_none() {
                        if f.input.text.is_empty() {
                            field = field.child(
                                row()
                                    .key("stream-paste")
                                    .role("button")
                                    .label("Paste address from clipboard")
                                    .focusable(true)
                                    .cursor(rune::Cursor::Pointer)
                                    .h(28.)
                                    .px(10.)
                                    .center()
                                    .radius(6.)
                                    .fill(if t.light {
                                        color("#0f111a0a")
                                    } else {
                                        color("#ffffff12")
                                    })
                                    .hover(t.hover)
                                    .on_press(|_: &mut State, tx: &mut Tx| {
                                        tx.read_clipboard(
                                            |s: &mut State, content: &rune::ClipboardContent, tx| {
                                                let text = content.text().trim();
                                                if text.is_empty() {
                                                    return;
                                                }
                                                let clean = text
                                                    .lines()
                                                    .map(str::trim)
                                                    .find(|line| !line.is_empty())
                                                    .unwrap_or("");
                                                if clean.is_empty() {
                                                    return;
                                                }
                                                if let Some(f) = s.stream_form.as_mut() {
                                                    f.input.clear();
                                                    f.input.paste(clean);
                                                    f.error = None;
                                                    tx.focus("stream-input", false);
                                                }
                                            },
                                        );
                                    })
                                    .child(t.label("Paste", 12.5, 500., t.muted)),
                            );
                        } else {
                            field = field.child(
                                t.icon_btn("stream-clear", "Clear address", &s.icons.x, false)
                                    .size(28., 28.)
                                    .on_press(|s: &mut State, tx: &mut Tx| {
                                        if let Some(f) = s.stream_form.as_mut() {
                                            f.input.clear();
                                            f.error = None;
                                            tx.focus("stream-input", false);
                                        }
                                    }),
                            );
                        }
                    }
                    field
                })
                .child(
                    t.label(
                        hint,
                        13.,
                        400.,
                        if f.error.is_some() { t.bad } else { t.muted },
                    )
                    .w(width - 44.)
                    .wrap(),
                ),
        )
        .child(
            row().w_full().center_y().child(el().grow(1.)).child(
                t.primary_icon_btn(
                    "play-stream",
                    if torrent { "Connect" } else { "Play" },
                    &s.icons.play,
                )
                .h(36.)
                .radius(8.)
                .on_press(submit),
            ),
        );
    col()
        .key("stream-backdrop")
        .size(w, h)
        .absolute(0., 0.)
        .center()
        .fill(color("#02030899"))
        .child(panel)
}
