//! Undo one close action, even when it removed several tabs. Only locations
//! and viewer settings survive here, never an editor buffer or media decoder.
use super::*;

pub(crate) struct Closed {
    index: usize,
    pub(super) tab: session::Tab,
    batch: u64,
    next_id_at_close: u64,
    selected: bool,
    audio_tabs: bool,
}

impl State {
    pub(crate) fn remember_closed(&mut self, index: usize, doc: &Doc, batch: u64) {
        if doc.error.is_some() || doc.video.remote() {
            return;
        }
        if let Some(tab) = session::Tab::capture(doc) {
            self.remembered.remember(&tab);
            self.closed.push_front(Closed {
                index,
                tab,
                batch,
                next_id_at_close: self.next_id,
                selected: self.active == Some(index),
                audio_tabs: self.audio_tabs,
            });
        }
    }

    pub(crate) fn last_close_count(&self) -> usize {
        let Some(first) = self.closed.front() else {
            return 0;
        };
        self.closed
            .iter()
            .take_while(|c| c.batch == first.batch)
            .count()
    }

    pub(crate) fn trim_closed(&mut self) {
        // Keep the last action intact and drop any older partial group.
        let mut end = 12.max(self.last_close_count());
        if let Some(cut) = self.closed.get(end) {
            while end > 0 && self.closed[end - 1].batch == cut.batch {
                end -= 1;
            }
        }
        self.closed.truncate(end);
    }

    pub(crate) fn reopen_tab(&mut self) {
        let count = self.last_close_count();
        if count <= 1 {
            self.reopen_at(0);
            return;
        }
        let batch = self.closed.drain(..count).collect::<Vec<_>>();
        self.restore_closed(batch, false);
    }

    pub(crate) fn reopen_at(&mut self, index: usize) {
        if let Some(closed) = self.closed.remove(index) {
            self.restore_closed(vec![closed], true);
        }
    }

    fn restore_closed(&mut self, batch: Vec<Closed>, single: bool) {
        self.feedback = None;
        let audio_tabs = batch[0].audio_tabs;
        let mut target = None;
        let mut missing = 0;
        let mut error = None;
        // A file may have been opened again from the launcher. Reuse that
        // live view (and any edits) once, but keep intentional duplicates.
        let mut reusable: HashMap<PathBuf, Vec<u64>> = HashMap::new();
        for d in &self.docs {
            if d.id >= batch[0].next_id_at_close
                && let Some(path) = &d.path
            {
                reusable.entry(path.clone()).or_default().push(d.id);
            }
        }
        // Only activate the final selection. Opening each tab in sequence would
        // briefly play every video and interrupt a surviving active player.
        for entry in batch {
            let path = &entry.tab.path;
            let select = single || entry.selected;
            let at = entry.index.saturating_sub(missing);
            if let Some(id) = reusable.get_mut(path).and_then(Vec::pop) {
                if select {
                    target = Some(id);
                }
                if !single && let Some(from) = self.docs.iter().position(|d| d.id == id) {
                    self.move_tab(from, at.min(self.docs.len() - 1));
                }
                continue;
            }
            let end = self.docs.len();
            self.append_files(std::slice::from_ref(path));
            let Some(doc) = self.docs.get_mut(end) else {
                missing += 1;
                error = Some(self.message.clone());
                continue;
            };
            entry.tab.resume(doc);
            if select {
                target = Some(doc.id);
            }
            self.move_tab(end, at.min(end));
        }
        if audio_tabs && self.docs.iter().filter(|d| d.kind() == Kind::Audio).count() > 1 {
            self.audio_tabs = true;
        }
        if let Some(index) = self.docs.iter().position(|d| Some(d.id) == target) {
            self.select_tab(index);
        }
        if let Some(error) = error {
            self.message = error;
        }
        self.read_songs();
    }
}
