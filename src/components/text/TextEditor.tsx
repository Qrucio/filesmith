import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useEditor, useEditorState } from "@tiptap/react";
import { Placeholder } from "@tiptap/extensions";
import { SuggestionPluginKey } from "@tiptap/suggestion";
import { Check, CheckCheck, CodeXml, Copy, Maximize, Minimize, Minus, Plus, X } from "lucide-react";
import { download } from "../../lib/export";
import { binary, filename, plainText, textDocument } from "../../lib/text";
import { documentExtensions, htmlFragment, markdown } from "../../lib/text-engine";
import {
  cleaned,
  pasteInto,
  replaceDocument,
  selectionText,
  type Cleanup,
  type RevertPaste,
} from "../../lib/text-edits";
import type { TextDrafts } from "../../state/useTextDrafts";
import { SlashCommands } from "./blocks";
import { LinkDialog, Toolbar } from "./Toolbar";
import { Inspector, type CopyMode } from "./Inspector";
import { WordPages } from "./WordPages";
import { useWordZoom, usePaperTone } from "./useWordView";
import { pageMargin } from "../../lib/text-layout";
import { useOutput } from "./useOutput";
import "../../styles/text-editor.css";

interface Props {
  text: TextDrafts;
  focus: boolean;
  onFocus: (focus: boolean) => void;
  onNotice: (notice: { text: string; error?: boolean }) => void;
}

const zoomLevels = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];
const wordLevels = [25, 33, ...zoomLevels];
const zoomShortcuts = new Map<string, -1 | 0 | 1>([
  ["+", 1],
  ["=", 1],
  ["-", -1],
  ["0", 0],
]);

function countWords(text: string) {
  let words = 0;
  let inWord = false;
  for (const char of text) {
    const space = /\s/u.test(char);
    if (!space && !inWord) words++;
    inWord = !space;
  }
  return words;
}

export default function TextEditor({ text, focus, onFocus, onNotice }: Props) {
  const draft = text.drafts[0];
  const { format } = draft.settings;
  const [link, setLink] = useState(false);
  const [source, setSource] = useState(false);
  const [zoom, setZoom] = useState(100);
  const [pages, setPages] = useState(1);
  const extensions = useMemo(
    () => [
      ...documentExtensions,
      Placeholder.configure({ placeholder: "Paste text or start typing. Use / for commands." }),
      SlashCommands.configure({ onLink: () => setLink(true) }),
    ],
    [],
  );
  const scroll = useRef<HTMLDivElement>(null);
  const word = format === "docx";
  const paperTone = usePaperTone();
  const wordZoom = useWordZoom(scroll, draft.settings);
  const levels = word ? wordLevels : zoomLevels;
  const percent = word ? wordZoom.percent : zoom;
  const caretTop = useRef<number | null>(null);
  const [revert, setRevert] = useState<RevertPaste>();
  const pendingSave = useRef<typeof draft | null>(null);
  const shift = useRef(false);
  const editor = useEditor({
    extensions,
    content: draft.body,
    enablePasteRules: false,
    onCreate: ({ editor }) => {
      if (!document.activeElement?.closest("input, textarea, select, dialog")) {
        editor.commands.focus(draft.original || draft.note ? "start" : "end");
      }
    },
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-label": "Document body",
        "aria-multiline": "true",
        spellcheck: "true",
      },
      clipboardTextSerializer: (_, view) => selectionText(view.state),
      handleDOMEvents: {
        keydown: (_, event) => {
          shift.current = event.shiftKey;
          return false;
        },
        keyup: (_, event) => {
          shift.current = event.shiftKey;
          return false;
        },
        blur: () => {
          shift.current = false;
          return false;
        },
        paste: (_, event) => {
          if (event.clipboardData?.files.length) return true;
          // Preserve ProseMirror's native slice metadata on internal copies.
          if (!shift.current && event.clipboardData?.getData("text/html").includes("data-pm-slice="))
            return false;
          return handlePaste(event);
        },
        drop: (_, event) => !!event.dataTransfer?.files.length,
      },
      handleKeyDown: (view, event) => {
        if (event.key === "Escape" && !SuggestionPluginKey.getState(view.state)?.active) onFocus(false);
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
          setLink(true);
          return true;
        }
        return false;
      },
    },
    onUpdate: ({ editor }) => {
      setRevert(undefined);
      text.update(draft.id, { body: editor.getJSON(), detected: false, note: undefined });
    },
  });

  function changeZoom(step: -1 | 0 | 1) {
    const next =
      step === 0 ? null : step > 0 ? levels.find((v) => v > percent) : levels.findLast((v) => v < percent);
    if (next === undefined) return;
    if ((next ?? (word ? wordZoom.fit : 100)) === percent) {
      if (word) wordZoom.set(next);
      return;
    }
    const bounds = scroll.current!.getBoundingClientRect();
    const { top, bottom } = editor.view.coordsAtPos(editor.state.selection.head);
    caretTop.current = bottom > bounds.top && top < bounds.bottom ? top : null;
    if (word) wordZoom.set(next);
    else setZoom(next ?? 100);
  }

  // Keep the current line in place as the text reflows, without an editor transaction.
  useLayoutEffect(() => {
    if (caretTop.current === null || !scroll.current) return;
    scroll.current.scrollTop += editor.view.coordsAtPos(editor.state.selection.head).top - caretTop.current;
    caretTop.current = null;
  }, [percent, editor]);

  function handlePaste(event: ClipboardEvent) {
    const raw = event.clipboardData?.getData("text/plain") ?? "";
    const html = event.clipboardData?.getData("text/html") ?? "";
    if (!raw && !html) return false;
    event.preventDefault();
    try {
      const empty = editor.isEmpty;
      const alternate = pasteInto(editor, raw, html, shift.current);
      setRevert(alternate);
      if (empty && raw && draft.original === undefined) text.update(draft.id, { original: raw });
    } catch {
      if (raw) pasteInto(editor, raw, "", true);
      onNotice({ text: raw ? "Pasted as plain text." : "Couldn’t read the clipboard.", error: !raw });
    }
    return true;
  }

  const { doc } = editor.state;
  const output = useOutput(doc, draft, source);
  const { words, characters } = useMemo(() => {
    const body = doc.textBetween(0, doc.content.size, "\n", "\n");
    return { words: countWords(body), characters: body.length };
  }, [doc]);
  const selectionWords = useEditorState({
    editor,
    selector: ({ editor: ed }) => {
      const { from, to, empty } = ed.state.selection;
      if (empty) return 0;
      return countWords(ed.state.doc.textBetween(from, to, "\n", "\n"));
    },
  });
  const readMinutes = words > 0 ? Math.max(1, Math.ceil(words / 220)) : 0;
  const saveStatus = text.saved === false ? "In memory only" : text.saved ? "Saved in this tab" : "Saving…";
  const sourceLabel = format === "md" ? "Markdown" : format === "txt" ? "Plain text" : "HTML";

  function save() {
    pendingSave.current = null;
    if (!output.blob || output.error) {
      if (output.error) onNotice({ text: output.error, error: true });
      else {
        pendingSave.current = draft;
        onNotice({ text: "Preparing " + filename(draft) + "…" });
      }
      return;
    }
    download(output.blob, filename(draft));
    onNotice({ text: "Downloading " + filename(draft) });
  }

  // A shortcut during a worker render applies only to that exact revision.
  useEffect(() => {
    if (!pendingSave.current) return;
    if (pendingSave.current !== draft) {
      pendingSave.current = null;
      onNotice({ text: "Document changed. Download again to save the latest version." });
    } else if (output.blob || output.error) save();
  });

  async function copy(mode: CopyMode) {
    try {
      const plain = plainText(doc);
      let message = "Text copied";
      if (mode === "formatted" || (mode === "output" && binary(format))) {
        if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") {
          await navigator.clipboard.writeText(plain);
          message = "This browser only supports plain text. Copied without formatting.";
        } else {
          const data: Record<string, Blob> = {
            "text/plain": new Blob([plain], { type: "text/plain" }),
            "text/html": new Blob([htmlFragment(doc)], { type: "text/html" }),
          };
          const file = mode === "output" ? output.blob : undefined;
          const type = file && "web " + file.type;
          if (file && type && ClipboardItem.supports?.(type)) {
            data[type] = file;
            message = format.toUpperCase() + " and formatted text copied";
          } else {
            message = file
              ? "Formatted text copied. Download for the complete file."
              : "Formatted text copied";
          }
          await navigator.clipboard.write([new ClipboardItem(data)]);
        }
      } else {
        const value =
          mode === "original"
            ? draft.original
            : mode === "plain"
              ? plain
              : mode === "md"
                ? markdown(doc.toJSON())
                : mode === "html"
                  ? htmlFragment(doc)
                  : output.source;
        if (value === undefined) return;
        await navigator.clipboard.writeText(value);
        if (mode === "source" || mode === "output") message = sourceLabel + " copied";
      }
      onNotice({ text: message });
    } catch {
      onNotice({ text: "Couldn’t copy. Allow clipboard access or select and copy the text.", error: true });
    }
  }

  function cleanup(action: Cleanup) {
    if (!replaceDocument(editor, cleaned(doc, action))) onNotice({ text: "No changes needed" });
    editor.commands.focus();
  }
  function usePlain() {
    if (revert) replaceDocument(editor, revert.doc, revert.at);
    else if (draft.original) {
      replaceDocument(editor, editor.schema.nodeFromJSON(textDocument(draft.original)));
      text.update(draft.id, { detected: false, settings: { ...draft.settings, format: "txt" } });
    }
    editor.commands.focus();
  }

  const onWindowKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || document.querySelector("dialog[open]")) return;
    if (event.key === "Escape") onFocus(false);
    if (
      (event.metaKey || event.ctrlKey) &&
      !event.altKey &&
      !event.shiftKey &&
      event.key.toLowerCase() === "p"
    ) {
      event.preventDefault();
      if (!event.repeat) window.print();
      return;
    }
    if (
      (event.metaKey || event.ctrlKey) &&
      !event.altKey &&
      !event.isComposing &&
      !(event.target instanceof HTMLInputElement)
    ) {
      const step = zoomShortcuts.get(event.key);
      if (step !== undefined) {
        event.preventDefault();
        changeZoom(step);
        return;
      }
    }
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      if (!event.repeat) save();
    }
  });
  const onWindowPaste = useEffectEvent((event: ClipboardEvent) => {
    if (
      event.defaultPrevented ||
      event.clipboardData?.files.length ||
      document.querySelector("dialog[open]")
    )
      return;
    if (event.target instanceof Element && event.target.closest("input,textarea,[contenteditable]")) return;
    if (handlePaste(event)) editor.commands.focus();
  });
  useEffect(() => {
    window.addEventListener("keydown", onWindowKeyDown);
    window.addEventListener("paste", onWindowPaste);
    return () => {
      window.removeEventListener("keydown", onWindowKeyDown);
      window.removeEventListener("paste", onWindowPaste);
    };
  }, []);

  return (
    <main className={focus ? "workspace text-workspace focused" : "workspace text-workspace"}>
      <style media="print">{`@page { size: ${draft.settings.page === "Letter" ? "letter" : "A4"}; margin: ${pageMargin(draft.settings)}in; }`}</style>
      <section className="text-editor" aria-label="Text editor">
        <div className="text-utilities">
          <Toolbar editor={editor} settings={draft.settings} onLink={() => setLink(true)} />
          <button
            className="quiet source-toggle"
            aria-pressed={source}
            aria-label="Source"
            title="Inspect source"
            onClick={() => setSource(!source)}
          >
            <CodeXml />
            <span>Source</span>
          </button>
        </div>
        {(draft.note || draft.detected || revert) && (
          <div className="parse-note">
            {draft.note || "Markdown detected"}
            {(draft.detected || revert) && (
              <button className="quiet" onClick={usePlain}>
                Use plain text
              </button>
            )}
            <button
              className="icon"
              aria-label="Dismiss import note"
              onClick={() => {
                setRevert(undefined);
                text.update(draft.id, { note: undefined, detected: false });
              }}
            >
              <X size={14} />
            </button>
          </div>
        )}
        <div
          className={source ? "writing-panes split-source" : "writing-panes"}
          data-format={format}
          style={
            {
              "--text-zoom": (word ? Math.max(percent, 100) : zoom) / 100,
              "--print-size": draft.settings.size + "pt",
            } as CSSProperties
          }
        >
          <div
            ref={scroll}
            className={word ? "writing-scroll word-scroll" : "writing-scroll"}
            onClick={(event) => {
              if (event.currentTarget === event.target) editor.commands.focus("end");
            }}
          >
            <WordPages
              editor={editor}
              settings={draft.settings}
              percent={percent}
              tone={paperTone.tone}
              onPages={setPages}
            />
          </div>
          {source && (
            <div className="source-pane">
              <div className="line">
                <span>
                  {sourceLabel} {binary(format) ? "representation" : "source"}
                </span>
                <button
                  className="icon"
                  aria-label="Copy source"
                  title="Copy source"
                  onClick={() => copy("source")}
                >
                  <Copy />
                </button>
              </div>
              <textarea readOnly spellCheck={false} aria-label="Raw source" value={output.source ?? ""} />
            </div>
          )}
        </div>
        <footer className="writing-status">
          <div className="text-counts">
            <span>
              {selectionWords > 0
                ? `${selectionWords.toLocaleString()} / ${words.toLocaleString()} words`
                : `${words.toLocaleString()} ${words === 1 ? "word" : "words"}`}
            </span>
            <span>
              {characters.toLocaleString()} {characters === 1 ? "character" : "characters"}
            </span>
            {readMinutes > 0 && <span>~{readMinutes} min read</span>}
            {word && (
              <span>
                {pages.toLocaleString()} {pages === 1 ? "page" : "pages"}
              </span>
            )}
          </div>
          <div
            className={text.saved === false ? "unsaved" : ""}
            role="status"
            aria-label={saveStatus}
            title={saveStatus}
          >
            {text.saved === false ? (
              "In memory only"
            ) : (
              <>
                {text.saved ? <CheckCheck /> : <Check />}
                <span>{saveStatus}</span>
              </>
            )}
          </div>
          <div
            className="text-zoom"
            role="group"
            aria-label="Text zoom"
            onMouseDown={(event) => event.preventDefault()}
          >
            <button
              className="icon"
              aria-label="Zoom out"
              title="Zoom out"
              disabled={percent <= levels[0]}
              onClick={() => changeZoom(-1)}
            >
              <Minus size={16} />
            </button>
            <button
              className="icon"
              aria-label="Reset zoom"
              title={word ? "Fit page width" : "Reset zoom to 100%"}
              onClick={() => changeZoom(0)}
            >
              <span aria-live="polite">{percent}%</span>
            </button>
            <button
              className="icon"
              aria-label="Zoom in"
              title="Zoom in"
              disabled={percent >= levels[levels.length - 1]}
              onClick={() => changeZoom(1)}
            >
              <Plus size={16} />
            </button>
          </div>
          <button
            className="quiet"
            aria-label={focus ? "Exit focus mode" : "Focus mode"}
            title={focus ? "Exit focus mode (Esc)" : "Focus mode"}
            onClick={() => {
              onFocus(!focus);
              editor.commands.focus();
            }}
          >
            {focus ? <Minimize /> : <Maximize />}
            <span>{focus ? "Exit focus" : "Focus"}</span>
          </button>
        </footer>
      </section>
      {!focus && (
        <Inspector
          paperTone={paperTone}
          text={text}
          doc={doc}
          output={output}
          onSave={save}
          onCopy={copy}
          onCleanup={cleanup}
        />
      )}
      {link && <LinkDialog editor={editor} close={() => setLink(false)} />}
    </main>
  );
}
