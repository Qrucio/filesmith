//! Freeze the requested set of documents by identity while the user decides.
//! A close-many operation must not remove even clean tabs before confirmation.
use super::*;

pub enum Request {
    One(u64),
    Group { keep: u64, remove: HashSet<u64> },
    Exit,
}
impl Request {
    fn includes(&self, id: u64) -> bool {
        match self {
            Self::One(target) => *target == id,
            Self::Group { remove, .. } => remove.contains(&id),
            Self::Exit => true,
        }
    }
    fn edited<'a>(&'a self, s: &'a State) -> impl Iterator<Item = &'a Doc> {
        s.docs.iter().filter(|d| self.includes(d.id) && d.dirty())
    }
}
impl Doc {
    pub fn dirty(&self) -> bool {
        self.text_meta.as_ref().is_some_and(|m| m.dirty)
            || self.pdf_annots.as_ref().is_some_and(|a| a.dirty)
            || self.pdf_pages_dirty
    }
}

pub fn defer(s: &mut State, request: Request) -> bool {
    if request.edited(s).next().is_none() {
        return false;
    }
    s.tab_menu = None;
    s.pending_close = Some(request);
    true
}

pub fn cancel(s: &mut State, tx: &mut Tx) {
    if matches!(s.pending_close.take(), Some(Request::Exit)) {
        tx.cancel_quit();
    }
    s.focus_document(tx);
    tx.animated();
}

fn finish(s: &mut State, tx: &mut Tx) {
    let Some(req) = s.pending_close.take() else {
        return;
    };
    match req {
        Request::One(id) => {
            if let Some(i) = s.docs.iter().position(|d| d.id == id) {
                s.close_now(i);
            }
        }
        Request::Group { keep, remove } => {
            let indices: HashSet<_> = s
                .docs
                .iter()
                .enumerate()
                .filter_map(|(i, d)| remove.contains(&d.id).then_some(i))
                .collect();
            s.close_matching_now(keep, |i| indices.contains(&i));
        }
        Request::Exit => {
            tx.request_quit();
            return;
        }
    }
    s.reveal(tx);
}

fn discard(s: &mut State, tx: &mut Tx) {
    // Quit hooks will re-check the documents. Only explicit discard clears
    // their flags without writing a file.
    if matches!(s.pending_close, Some(Request::Exit)) {
        for d in &mut s.docs {
            if let Some(m) = d.text_meta.as_mut() {
                m.dirty = false;
            }
            if let Some(a) = d.pdf_annots.as_mut() {
                a.dirty = false;
            }
            d.pdf_pages_dirty = false;
        }
    }
    finish(s, tx);
}

fn review(s: &mut State, id: u64, tx: &mut Tx) {
    cancel(s, tx);
    if let Some(index) = s.docs.iter().position(|d| d.id == id) {
        s.select_tab(index);
        s.reveal(tx);
    }
}

// Rich documents may need Save As. Two edited views of the same file must
// also be resolved individually rather than silently overwriting each other.
fn can_save_all(req: &Request, s: &State) -> bool {
    let mut paths = HashSet::new();
    req.edited(s).all(|d| {
        let text_ok = d.body.is_some()
            && d.text_meta.as_ref().is_some_and(|m| m.baseline.is_some());
        let pdf_ok = d.kind() == Kind::Pdf && (d.pdf_annots.is_some() || d.pdf_pages_dirty);
        (text_ok || pdf_ok) && d.path.as_ref().is_some_and(|path| paths.insert(path))
    })
}

fn save_all(s: &mut State) -> Result<(), (u64, String)> {
    let Some(req) = s.pending_close.as_ref() else {
        return Ok(());
    };
    let mut files = Vec::new();
    let mut paths = HashSet::new();
    // Preflight every destination before the first write. An external edit to
    // a background tab should never be lost because the user chose Save all.
    for d in req.edited(s) {
        let problem = |why: &str| (d.id, format!("{} {why}", d.source_name()));
        let path = d
            .path
            .as_ref()
            .ok_or_else(|| problem("needs a file name."))?;
        let dest = path
            .canonicalize()
            .map_err(|_| problem("couldn’t be found. Save a copy instead."))?;
        if !paths.insert(dest) {
            return Err(problem("is edited in two tabs. Save them separately."));
        }
        if d.kind() == Kind::Pdf {
            files.push((d.id, path.clone(), true));
            continue;
        }
        let disk = writing::read_text(path, &engine::extension(path))
            .map_err(|_| problem("couldn’t be read. Check the file before saving."))?;
        let meta = d.text_meta.as_ref().unwrap();
        if meta.baseline.as_deref() != Some(disk.content.as_str())
            || meta.crlf != disk.crlf && disk.content.contains('\n')
        {
            return Err(problem("changed on disk. Review before saving."));
        }
        files.push((d.id, path.clone(), false));
    }
    for (id, path, is_pdf) in files {
        let res = if is_pdf {
            pdf_annot::ui::save_pdf_to_path(s, id, path, false).map_err(|e| e.to_string())
        } else {
            text_view::save_to_path(s, id, path, false)
        };
        res.map_err(|e| (id, format!("Couldn’t save changes. {e}")))?;
    }
    Ok(())
}

fn primary(s: &mut State, tx: &mut Tx) {
    let Some(req) = &s.pending_close else { return };
    let Some(doc) = req.edited(s).next() else {
        finish(s, tx);
        return;
    };
    let id = doc.id;
    let is_pdf = doc.kind() == Kind::Pdf;
    let result = if req.edited(s).nth(1).is_some() {
        if !can_save_all(req, s) {
            review(s, id, tx);
            return;
        }
        save_all(s)
    } else if doc
        .text_meta
        .as_ref()
        .is_some_and(|m| m.format == writing::TextFormat::Docx)
    {
        review(s, id, tx);
        text_view::save(s, true, tx);
        return;
    } else if let Some(path) = doc.path.clone() {
        let res = if is_pdf {
            pdf_annot::ui::save_pdf_to_path(s, id, path, false).map_err(|e| e.to_string())
        } else {
            text_view::save_to_path(s, id, path, false)
        };
        res.map_err(|e| (id, format!("Couldn’t save changes. {e}")))
    } else {
        review(s, id, tx);
        return;
    };
    match result {
        Ok(()) => finish(s, tx),
        Err((id, message)) => {
            review(s, id, tx);
            s.message = message;
        }
    }
}
pub fn key(s: &mut State, key: &Key, tx: &mut Tx) -> bool {
    match key {
        Key::Escape => cancel(s, tx),
        Key::Command('s') | Key::Enter => primary(s, tx),
        _ => return false,
    }
    true
}
pub fn dialog(s: &State, t: &Theme, w: f32, h: f32) -> Option<El> {
    let request = s.pending_close.as_ref()?;
    let mut docs = request.edited(s);
    let first = docs.next()?;
    let count = 1 + docs.count();
    let copy = first
        .text_meta
        .as_ref()
        .is_some_and(|m| m.format == writing::TextFormat::Docx);
    let title = if count > 1 {
        format!("{count} files have unsaved changes")
    } else {
        "Save changes before closing?".into()
    };
    let details = if count > 1 {
        let mut list = col()
            .key("unsaved-list")
            .w_full()
            .max_h((h - 212.).clamp(48., 192.))
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_margin(4.);
        let same_folder = request.edited(s).all(|d| {
            d.path.as_ref().and_then(|p| p.parent()) == first.path.as_ref().and_then(|p| p.parent())
        });
        let mut seen = HashSet::new();
        let duplicate = request.edited(s).any(|d| !seen.insert(&d.path));
        let compact = same_folder && !duplicate;
        for (idx, doc) in s
            .docs
            .iter()
            .enumerate()
            .filter(|(_, d)| request.includes(d.id) && d.dirty())
        {
            let id = doc.id;
            let name = doc.source_name();
            let folder = doc
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let mut description = col()
                .grow(1.)
                .gap(2.)
                .child(t.label(&name, 14., 500., t.ink).w(350.).truncate_middle());
            if !compact {
                let subtitle = if duplicate {
                    format!("Tab {}  ·  {folder}", idx + 1)
                } else {
                    folder
                };
                description = description.child(
                    t.label(subtitle, 12., 400., t.soft)
                        .w(350.)
                        .truncate_middle(),
                );
            }
            list = list.child(
                row()
                    .key(format!("review-{id}"))
                    .role("button")
                    .label(format!("Review {name}"))
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .h(if compact { 38. } else { 48. })
                    .px(10.)
                    .gap(8.)
                    .center_y()
                    .radius(8.)
                    .hover(t.hover)
                    .child(description)
                    .child(t.icon(&s.icons.chevron_right, 14., t.soft))
                    .on_press(move |s: &mut State, tx: &mut Tx| review(s, id, tx)),
            );
        }
        col()
            .w_full()
            .gap(10.)
            .child(t.label("Choose a file to review its changes.", 14., 400., t.muted))
            .child(list.fill(t.field).radius(9.))
    } else {
        t.label(first.source_name(), 14., 400., t.muted)
            .w(408.)
            .truncate_middle()
    };
    let action = if count > 1 {
        if can_save_all(request, s) {
            "Save all"
        } else {
            "Review first"
        }
    } else if copy {
        "Save copy…"
    } else {
        "Save"
    };
    let panel = ui::floating(col().key("unsaved-changes"))
        .modal(false, |s: &mut State| s.pending_close = None)
        .on_escape(cancel)
        .w(452.)
        .padding(22.)
        .gap(8.)
        .radius(15.)
        .fill(t.stage)
        .border(1., t.edge)
        .shadow(10., 32., color("#00000055"))
        .child(t.label(title, 19., 600., t.ink))
        .child(details)
        .child(el().h(10.))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.)
                .child(
                    t.ghost_icon_label("cancel-close", "Cancel", &s.icons.x, false)
                        .on_press(cancel),
                )
                .child(el().grow(1.))
                .child(
                    row()
                        .key("discard-changes")
                        .h(36.)
                        .px(10.)
                        .center()
                        .focusable(true)
                        .role("button")
                        .label("Discard changes")
                        .radius(8.)
                        .hover(t.hover)
                        .cursor(Cursor::Pointer)
                        .on_press(discard)
                        .child(t.label(
                            if count > 1 { "Discard all" } else { "Discard" },
                            14.,
                            500.,
                            t.bad,
                        )),
                )
                .child(
                    t.primary_icon_btn("save-close", action, &s.icons.save)
                        .h(36.)
                        .on_press(primary),
                ),
        );
    Some(
        col()
            .key("close-scrim")
            .size(w, h)
            .absolute(0., 0.)
            .center()
            .fill(color(if t.light { "#12131c66" } else { "#02030888" }))
            .child(panel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited_state() -> State {
        let mut s = State::empty();
        for (i, name) in ["one.md", "two.md", "three.md"].iter().enumerate() {
            let mut doc = State::make_doc(
                i as u64,
                Some(PathBuf::from(name)),
                String::new(),
                Kind::Text,
            );
            doc.loading = false;
            doc.text_meta = Some(text_view::TextMeta::from_loaded(&writing::LoadedText {
                format: writing::TextFormat::Markdown,
                content: String::new(),
                crlf: false,
                html_shell: None,
            }));
            doc.text_meta.as_mut().unwrap().dirty = i == 1;
            s.docs.push(doc);
        }
        s.active = Some(0);
        s
    }
    #[test]
    fn close_respects_dirty_background_documents() {
        let mut s = edited_state();
        s.close_tab(1);
        assert!(matches!(s.pending_close, Some(Request::One(1))));
        assert_eq!(s.docs.len(), 3);
        assert_eq!(s.active, Some(0));
        assert!(defer(&mut s, Request::Exit));
        s.pending_close = None;
        s.docs[1].text_meta.as_mut().unwrap().dirty = false;
        assert!(!defer(&mut s, Request::Exit));
    }
    #[test]
    fn save_all_checks_every_file_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = edited_state();
        for d in &mut s.docs {
            let path = dir.path().join(d.source_name());
            std::fs::write(&path, "").unwrap();
            d.path = Some(path);
            d.body = Some(TextEdit::new("edit"));
            d.text_meta.as_mut().unwrap().dirty = true;
        }
        assert!(defer(&mut s, Request::Exit));
        assert!(can_save_all(s.pending_close.as_ref().unwrap(), &s));
        std::fs::write(dir.path().join("three.md"), "external edit").unwrap();
        assert_eq!(save_all(&mut s).unwrap_err().0, 2);
        assert!(s.docs.iter().all(Doc::dirty));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("one.md")).unwrap(),
            ""
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("three.md")).unwrap(),
            "external edit"
        );
        s.docs[2].path = s.docs[1].path.clone();
        assert!(!can_save_all(s.pending_close.as_ref().unwrap(), &s));
    }

    #[test]
    fn group_waits_before_closing_any_tab() {
        let mut s = edited_state();
        let remove = HashSet::from([1, 2]);
        assert!(defer(&mut s, Request::Group { keep: 0, remove }));
        assert_eq!(s.pending_close.as_ref().unwrap().edited(&s).count(), 1);
        assert!(!defer(&mut s, Request::One(2)));
    }
}
