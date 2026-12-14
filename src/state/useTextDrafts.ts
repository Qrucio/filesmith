import { useEffect, useState } from "react";
import { defaults, makeDraft, textDocument, type Draft } from "../lib/text";

interface Notebook {
  drafts: Draft[];
  open: boolean;
}

const storageKey = "filesmith.text.v1";

function restore(): Notebook {
  try {
    const saved = JSON.parse(sessionStorage.getItem(storageKey) ?? "null");
    if (Array.isArray(saved?.drafts) && saved.drafts.length) {
      const drafts = saved.drafts.map((d: Draft & { extension?: string }) => {
        if (d.settings) return { ...d, settings: { ...defaults, ...d.settings } };
        // Migrate session drafts from the original plain text editor without re-parsing them.
        return makeDraft({
          id: d.id,
          title: d.title,
          body: typeof d.body === "string" ? textDocument(d.body) : d.body,
          settings: { ...defaults, format: d.extension === "txt" ? "txt" : "md" },
        });
      });
      return { open: saved.open, drafts };
    }
  } catch {
    // Storage may be disabled in a private tab.
  }
  return { drafts: [], open: false };
}

export function useTextDrafts() {
  const [book, setBook] = useState(restore);
  const [lastSave, setLastSave] = useState<{ book: Notebook; ok: boolean }>();
  const saved = lastSave?.book === book ? lastSave.ok : undefined;
  useEffect(() => {
    if (!book.drafts.length) {
      try {
        sessionStorage.removeItem(storageKey);
      } catch {
        /* In-memory only. */
      }
      return;
    }
    function save() {
      try {
        sessionStorage.setItem(storageKey, JSON.stringify(book));
        setLastSave({ book, ok: true });
      } catch {
        setLastSave({ book, ok: false });
      }
    }
    const timer = window.setTimeout(save, 350);
    window.addEventListener("pagehide", save);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pagehide", save);
    };
  }, [book]);

  function add(drafts: Draft[]) {
    setBook((prev) => {
      const taken = new Set(prev.drafts.map((d) => d.title || "Untitled"));
      let index = 1;
      const next = drafts.map((draft) => {
        if (draft.title) return draft;
        let title = "Untitled";
        while (taken.has(title)) title = "Untitled " + ++index;
        taken.add(title);
        return title === "Untitled" ? draft : { ...draft, title };
      });
      return { open: true, drafts: [...next, ...prev.drafts] };
    });
  }
  function create() {
    add([makeDraft()]);
  }
  function duplicate() {
    const { id: _id, ...draft } = book.drafts[0];
    const base = (draft.title || "Untitled") + " copy";
    let title = base;
    let n = 2;
    while (book.drafts.some((d) => d.title === title)) title = base + " " + n++;
    add([makeDraft({ ...draft, title })]);
  }
  function select(draft = book.drafts[0]) {
    if (!draft) return create();
    setBook((prev) => ({ open: true, drafts: [draft, ...prev.drafts.filter((d) => d.id !== draft.id)] }));
  }
  function update(id: string, patch: Partial<Omit<Draft, "id">>) {
    setBook((prev) => ({
      ...prev,
      drafts: prev.drafts.map((d) => (d.id === id ? { ...d, ...patch } : d)),
    }));
  }
  function discard() {
    setBook((prev) => ({ open: prev.drafts.length > 1, drafts: prev.drafts.slice(1) }));
  }
  function close() {
    setBook((prev) => (prev.open ? { ...prev, open: false } : prev));
  }

  return { ...book, saved, add, create, duplicate, select, update, discard, close };
}

export type TextDrafts = ReturnType<typeof useTextDrafts>;
