import { lazy, Suspense, useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { Check, CircleAlert, Files, X } from "lucide-react";
import { TopBar } from "./components/TopBar";
import { EmptyState } from "./components/EmptyState";
import { Specimen } from "./components/Specimen";
import { Instrument } from "./components/Instrument";
import { Batch } from "./components/Batch";
import { isTextFile, filename } from "./lib/text";
import { useTextDrafts } from "./state/useTextDrafts";
import { useWorkbench } from "./state/useWorkbench";
import { bytes, parseSize } from "./lib/format";
import { outputName } from "./lib/conversion";
import { copyImage, download } from "./lib/export";
import { haptic } from "./lib/haptics";
import { useSheetDrag } from "./lib/sheetDrag";
import { SpeedInsights } from "@vercel/speed-insights/react";
import { Analytics } from "@vercel/analytics/react";
import type { Doc, Preferences } from "./lib/types";

const hosted = location.hostname !== "127.0.0.1" && location.hostname !== "localhost";

const emptyEdits: NonNullable<Doc["pdfEdits"]> = [];
const TextEditor = lazy(() => import("./components/text/TextEditor"));
const PdfEditor = lazy(() => import("./components/PdfEditor"));
const VideoEditor = lazy(() => import("./components/VideoEditor"));
const AudioEditor = lazy(() => import("./components/AudioEditor"));

const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl";
const generalShortcuts = [
  [mod + " O", "Choose files"],
  [mod + " V", "Paste files or text"],
  ["← →", "Previous or next file"],
  ["?", "Show shortcuts"],
];

const imageShortcuts = [
  [mod + " O", "Choose files"],
  [mod + " V", "Paste files or text"],
  ["← →", "Previous or next file"],
  ["L", "Toggle magnifier"],
  ["Space", "Hold for image differences"],
  ["+ - 0", "Zoom or reset image"],
  ["← ↑ ↓ →", "Pan zoomed image"],
  [mod + " C", "Copy output image"],
  [mod + " Enter", "Download file"],
  ["Esc", "Return to batch"],
  ["?", "Show shortcuts"],
];

const pdfShortcuts = [
  [mod + " O", "Choose files"],
  ["Space", "Scroll page down (Shift: up)"],
  ["↑ ↓", "Scroll page"],
  ["Home End", "First or last page"],
  ["+ - 0", "Zoom or reset width"],
  ["F", "Toggle fullscreen viewer"],
  [mod + " Z", "Undo edit"],
  [mod + " Shift Z", "Redo edit"],
  [mod + " Enter", "Download file"],
  ["Esc", "Exit tool, fullscreen, or batch"],
  ["?", "Show shortcuts"],
];

const videoShortcuts = [
  ["Space", "Play or pause (or K)"],
  ["J L", "Seek back or forward 1s"],
  ["← →", "Step 1 frame (Shift: 1s)"],
  ["S", "Split at playhead"],
  ["I O", "Mark or cut range"],
  ["M", "Mute preview"],
  ["Delete", "Remove clip or cut range"],
  [mod + " Z", "Undo edit"],
  [mod + " Shift Z", "Redo edit"],
  [mod + " Enter", "Download file"],
  ["Esc", "Cancel mark or return to batch"],
  ["?", "Show shortcuts"],
];

const audioShortcuts = [
  ["Space", "Play or pause"],
  ["← →", "Seek (Shift: 1s)"],
  ["Home End", "Go to start or end"],
  ["S", "Split at playhead"],
  ["Q W", "Trim start or end"],
  ["I O", "Mark In or Out"],
  ["Delete", "Cut selection or clip"],
  [mod + " + Scroll", "Zoom waveform"],
  [mod + " Z", "Undo edit"],
  [mod + " Shift Z", "Redo edit"],
  [mod + " Enter", "Download file"],
  ["Esc", "Clear selection or return to batch"],
  ["?", "Show shortcuts"],
];

const writingShortcuts = [
  [mod + " B", "Bold"],
  [mod + " I", "Italic"],
  [mod + " U", "Underline"],
  [mod + " K", "Insert or edit link"],
  [mod + " +", "Zoom in"],
  [mod + " -", "Zoom out"],
  [mod + " 0", "Reset text zoom"],
  ["/", "Commands at line start"],
  ["Shift Enter", "Line break"],
  [mod + " Z", "Undo"],
  [mod + " Shift Z", "Redo"],
  [mod + " S", "Download output"],
  [mod + " P", "Print document"],
  ["Esc", "Leave focus mode"],
];

type ShortcutContext = "general" | "image" | "pdf" | "video" | "audio" | "writing";
const shortcutsByContext: Record<ShortcutContext, string[][]> = {
  general: generalShortcuts,
  image: imageShortcuts,
  pdf: pdfShortcuts,
  video: videoShortcuts,
  audio: audioShortcuts,
  writing: writingShortcuts,
};
const shortcutTitles: Record<ShortcutContext, string> = {
  general: "Keyboard shortcuts",
  image: "Image shortcuts",
  pdf: "PDF shortcuts",
  video: "Video shortcuts",
  audio: "Audio shortcuts",
  writing: "Writing shortcuts",
};

function ShortcutDialog({ onClose, context }: { onClose: () => void; context: ShortcutContext }) {
  const ref = useRef<HTMLDialogElement>(null);
  const sheetDrag = useSheetDrag(ref);

  useEffect(() => {
    ref.current?.showModal();
  }, []);

  return (
    <dialog
      ref={ref}
      aria-labelledby="shortcuts"
      onClose={onClose}
      {...sheetDrag}
      onClick={(e) => {
        if (e.target === e.currentTarget) ref.current?.close();
      }}
    >
      <div className="sheet-handle" aria-hidden="true" />
      <div className="shortcuts">
        <div className="line">
          <h2 id="shortcuts">{shortcutTitles[context]}</h2>
          <button className="icon" aria-label="Close shortcuts" onClick={() => ref.current?.close()}>
            <X />
          </button>
        </div>
        {shortcutsByContext[context].map(([keys, title]) => (
          <div key={keys} className="line">
            {title}
            <span>
              {keys.split(" ").map((key, i) => (
                <kbd key={`${key}-${i}`}>{key}</kbd>
              ))}
            </span>
          </div>
        ))}
      </div>
    </dialog>
  );
}

export default function App() {
  const { docs, active, addFiles, setActiveId, baseline, update, edit, rename, updateAll, remove, clear } =
    useWorkbench();
  const text = useTextDrafts();
  const [focus, setFocus] = useState(false);
  const [pdfViewerOnly, setPdfViewerOnly] = useState(() => new URLSearchParams(location.search).get("viewer") === "1");
  const [pdfExportForId, setPdfExportForId] = useState<string | null>(null);
  const [all, setAll] = useState(false);
  const [loupe, setLoupe] = useState(() => new URLSearchParams(location.search).get("loupe") === "1");
  const [diff, setDiff] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [help, setHelp] = useState(false);
  const [notice, setNotice] = useState<{ id: number; text: string; error?: boolean; leaving?: boolean }>();
  const noticeSeq = useRef(0);
  const showNotice = (next: { text: string; error?: boolean }) =>
    setNotice({ id: ++noticeSeq.current, ...next });
  const dismissNotice = () => {
    if (!notice || notice.leaving) return;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setNotice(undefined);
      return;
    }
    setNotice({ ...notice, leaving: true });
  };
  const [light, setLight] = useState(() => document.documentElement.dataset.theme === "light");
  const [loading, setLoading] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const batch = all && docs.length > 1;
  const pdfExportOpen = !!active && active.kind === "pdf" && !batch && pdfExportForId === active.id;
  const setPdfExportOpen = (open: boolean) => setPdfExportForId(open && active ? active.id : null);
  const pick = () => input.current?.click();
  const select = (id: string) => {
    setPdfExportForId(null);
    setActiveId(id);
    setAll(false);
  };
  function closeText() {
    setFocus(false);
    text.close();
  }

  function add(files: File[], prefs?: Preferences) {
    if (!files.length) return;
    setNotice(undefined);
    const writing = files.filter(isTextFile);
    const media = files.filter((file) => !isTextFile(file));
    if (media.length) {
      closeText();
      setPdfExportForId(null);
      setAll(media.length + docs.length > 1);
      addFiles(media, prefs);
    }
    if (writing.length) {
      showNotice({ text: "Reading document…" });
      void import("./lib/text-engine")
        .then(({ readDraft }) => Promise.allSettled(writing.map(readDraft)))
        .then((results) => {
          setNotice(undefined);
          const drafts = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
          if (drafts.length) {
            setFocus(false);
            text.add(drafts);
          }
          const failure = results.find((r) => r.status === "rejected");
          if (failure)
            showNotice({
              text:
                failure.reason instanceof TypeError ? "Choose a UTF-8 text file." : failure.reason.message,
              error: true,
            });
        })
        .catch(() => showNotice({ text: "Couldn’t load the document reader. Try again.", error: true }));
    }
  }

  async function load(names: string[], prefs?: Preferences, signal?: AbortSignal) {
    setLoading(true);
    try {
      const files = await Promise.all(
        names.map(async (name) => {
          const response = await fetch("/samples/" + name, { signal });
          if (!response.ok) throw new Error();
          const blob = await response.blob();
          return new File([blob], name, { type: blob.type });
        }),
      );
      if (!signal?.aborted) add(files, prefs);
    } catch {
      if (!signal?.aborted) {
        haptic.warning();
        showNotice({ text: "Couldn't open this sample. Try again or choose a local file.", error: true });
      }
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }

  const loadDemo = useEffectEvent(load);
  useEffect(() => {
    const params = new URLSearchParams(location.search);
    if (!params.has("demo")) return;
    const controller = new AbortController();
    const names = ["fjord-export.png", "ridge-clip.mp4", "afterglow.flac", "scan-pack.pdf"];
    const limit = parseSize(params.get("limit") ?? "");
    const timer = window.setTimeout(
      () =>
        loadDemo(
          params.get("demo") === "batch" ? names : names.slice(0, 1),
          limit ? { ceiling: limit } : undefined,
          controller.signal,
        ),
      0,
    );
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, []);

  function save(doc: Doc) {
    if (!doc.result || doc.result.blockedReason) return;
    const name = outputName(doc);
    download(doc.result.blob, name);
    haptic.success();
    showNotice({ text: `Downloading ${name} · ${bytes(doc.result.blob.size)}` });
  }

  async function copy(doc: Doc): Promise<boolean> {
    if (doc.kind !== "image" || !doc.result || doc.result.blockedReason) return false;
    try {
      await copyImage(doc.result.blob);
      haptic.success();
      showNotice({ text: "Image copied to clipboard" });
      return true;
    } catch {
      haptic.warning();
      showNotice({
        text: "Couldn't access the clipboard. Allow clipboard access or download the image.",
        error: true,
      });
      return false;
    }
  }

  useEffect(() => {
    if (!notice) return;
    if (notice.leaving) {
      const timer = window.setTimeout(() => setNotice(undefined), 180);
      return () => window.clearTimeout(timer);
    }
    const timer = window.setTimeout(
      () =>
        setNotice((prev) =>
          prev?.id === notice.id
            ? matchMedia("(prefers-reduced-motion: reduce)").matches
              ? undefined
              : { ...prev, leaving: true }
            : prev,
        ),
      notice.error ? 7000 : 3600,
    );
    return () => window.clearTimeout(timer);
  }, [notice]);

  // Keep shortcuts in sync with enabled controls on the first painted frame.
  useLayoutEffect(() => {
    const over = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes("Files")) return;
      e.preventDefault();
      if (!document.querySelector("dialog[open]")) setDragging(true);
    };
    const leave = (e: DragEvent) => {
      if (!e.relatedTarget) setDragging(false);
    };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      setDragging(false);
      if (!document.querySelector("dialog[open]")) add(Array.from(e.dataTransfer?.files ?? []));
    };
    const paste = (e: ClipboardEvent) => {
      if (e.defaultPrevented || document.querySelector("dialog[open]")) return;
      const files = Array.from(e.clipboardData?.files ?? []);
      if (files.length) {
        e.preventDefault();
        add(files);
        return;
      }
      if (
        text.open ||
        (e.target instanceof Element && e.target.closest("input,textarea,select,[contenteditable]"))
      )
        return;
      const body = e.clipboardData?.getData("text/plain") ?? "";
      const html = e.clipboardData?.getData("text/html") ?? "";
      if (body || html) {
        e.preventDefault();
        void import("./lib/text-engine")
          .then(({ pastedDraft }) => text.add([pastedDraft(body, html)]))
          .catch(() =>
            showNotice({ text: "Couldn’t parse the clipboard. Try pasting plain text.", error: true }),
          );
      }
    };
    const down = (e: KeyboardEvent) => {
      if (document.querySelector("dialog[open]") || e.defaultPrevented || e.altKey) return;
      const target = e.target;
      const key = e.key.toLowerCase();
      if ((e.ctrlKey || e.metaKey) && key === "o") {
        e.preventDefault();
        if (!e.repeat) pick();
        return;
      }
      if (text.open) return;
      if (
        target instanceof HTMLElement &&
        target.closest("input, textarea, select, [contenteditable], [role=slider]")
      )
        return;
      const single = active && !batch;
      if (e.metaKey || e.ctrlKey) {
        if (
          key === "c" &&
          single &&
          active.result &&
          active.kind === "image" &&
          !window.getSelection()?.toString()
        ) {
          e.preventDefault();
          if (!e.repeat) void copy(active);
        }
        if (key === "enter" && single && !e.repeat) {
          e.preventDefault();
          save(active);
        }
        return;
      }
      if (key === "?" && !e.repeat) {
        e.preventDefault();
        setHelp(true);
      }
      if (!single) return;
      if (key === "escape" && active.kind === "pdf" && pdfViewerOnly) {
        e.preventDefault();
        setPdfViewerOnly(false);
        return;
      }
      if (key === "escape" && docs.length > 1) setAll(true);
      if (key === "l" && !e.repeat && active.kind === "image") setLoupe((v) => !v);
      if (active.kind === "pdf" && target instanceof HTMLElement && target.closest(".workspace > section"))
        return;
      if (
        (key === "arrowright" || key === "arrowleft") &&
        !e.shiftKey &&
        active.kind !== "video" &&
        active.kind !== "audio" &&
        !(active.kind === "image" && document.querySelector(".stage.zoomed"))
      ) {
        const next = docs[docs.indexOf(active) + (key === "arrowright" ? 1 : -1)];
        if (next) {
          e.preventDefault();
          select(next.id);
        }
      }
      if (target instanceof HTMLElement && target.closest("button,a,summary")) return;
      if (key === " " && active.kind === "image") {
        e.preventDefault();
        setDiff(true);
      }
    };
    const reset = () => {
      setDiff(false);
      setDragging(false);
    };
    const up = (e: KeyboardEvent) => {
      if (e.key === " ") setDiff(false);
    };
    const pointer = () => {
      document.documentElement.dataset.pointer = "1";
    };
    const keyboard = (e: KeyboardEvent) => {
      if (["Tab", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)) {
        delete document.documentElement.dataset.pointer;
      }
    };
    window.addEventListener("pointerdown", pointer, true);
    window.addEventListener("keydown", keyboard, true);
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    window.addEventListener("paste", paste);
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("blur", reset);
    return () => {
      window.removeEventListener("pointerdown", pointer, true);
      window.removeEventListener("keydown", keyboard, true);
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
      window.removeEventListener("paste", paste);
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("blur", reset);
    };
  });

  useEffect(() => {
    const vv = window.visualViewport;
    if (!vv) return;
    let raf = 0;
    const sync = () => {
      const focused =
        document.activeElement instanceof HTMLElement &&
        !!document.activeElement.closest("input, textarea, select");
      if (focused && vv.height < window.innerHeight - 140) {
        document.documentElement.dataset.keyboard = "1";
      } else {
        delete document.documentElement.dataset.keyboard;
      }
    };
    const scheduleSync = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(sync);
    };
    vv.addEventListener("resize", sync);
    window.addEventListener("focusin", sync);
    window.addEventListener("focusout", scheduleSync);
    return () => {
      cancelAnimationFrame(raf);
      vv.removeEventListener("resize", sync);
      window.removeEventListener("focusin", sync);
      window.removeEventListener("focusout", scheduleSync);
      delete document.documentElement.dataset.keyboard;
    };
  }, []);

  function toggleLight() {
    const theme = light ? "dark" : "light";
    document.documentElement.dataset.theme = theme;
    const themeColor = theme === "light" ? "#fff8ef" : "#07080f";
    document.querySelectorAll('meta[name="theme-color"]').forEach((meta) => {
      meta.setAttribute("content", themeColor);
    });
    haptic.tap();
    setLight(!light);
    try {
      localStorage.setItem("theme", theme);
    } catch {
      /* Session-only theme */
    }
  }

  const workbench = !text.open && (
    <>
      {!active ? (
        <EmptyState
          onOpen={pick}
          onWrite={() => text.select()}
          onSample={(names) => load(names)}
          loading={loading}
          mod={mod}
          dragging={dragging}
        />
      ) : batch ? (
        <Batch
          docs={docs}
          baseline={baseline}
          updateAll={updateAll}
          onSelect={select}
          onSave={save}
          onRemove={remove}
          onClear={clear}
          onUpdate={update}
        />
      ) : (
        <main
          className={
            active.kind === "pdf"
              ? pdfViewerOnly
                ? "workspace pdf-workspace pdf-viewer-only"
                : "workspace pdf-workspace"
              : "workspace"
          }
        >
          {active.kind === "video" ? (
            <Suspense fallback={<div className="stage">Opening video…</div>}>
              <VideoEditor
                key={active.id}
                doc={active}
                onEdit={(timeline) => edit(active.id, { timeline })}
              />
            </Suspense>
          ) : active.kind === "audio" ? (
            <Suspense fallback={<div className="stage">Opening audio…</div>}>
              <AudioEditor
                key={active.id}
                doc={active}
                onEdit={(timeline) => edit(active.id, { timeline })}
              />
            </Suspense>
          ) : active.kind === "pdf" ? (
            <Suspense fallback={<div className="stage">Opening PDF…</div>}>
              <PdfEditor
                key={active.id}
                doc={active}
                edits={active.pdfEdits ?? emptyEdits}
                onEdit={(pdfEdits) => edit(active.id, { pdfEdits })}
                viewerOnly={pdfViewerOnly}
                onViewerOnlyChange={(next) => {
                  if (next) setPdfExportForId(null);
                  setPdfViewerOnly(next);
                }}
                exportOpen={pdfExportOpen}
                onExportOpenChange={setPdfExportOpen}
                onRemove={() => remove(active.id)}
                exportPanel={
                  <Instrument
                    key={active.id}
                    doc={active}
                    onSave={() => save(active)}
                    onCopy={() => copy(active)}
                    onChange={(prefs) => update(active.id, prefs)}
                    onRename={(stem) => rename(active.id, stem)}
                    multiple={docs.length > 1}
                    onRemove={() => remove(active.id)}
                    onClose={() => setPdfExportOpen(false)}
                  />
                }
                onNotice={showNotice}
              />
            </Suspense>
          ) : (
            <Specimen
              key={`preview-${active.id}`}
              doc={active}
              loupe={loupe}
              onToggleLoupe={() => setLoupe((v) => !v)}
              diff={diff}
            />
          )}
          {active.kind !== "pdf" && (
            <Instrument
              key={active.id}
              doc={active}
              onSave={() => save(active)}
              onCopy={() => copy(active)}
              onChange={(prefs) => update(active.id, prefs)}
              onRename={(stem) => rename(active.id, stem)}
              multiple={docs.length > 1}
              onRemove={() => remove(active.id)}
            />
          )}
        </main>
      )}
    </>
  );

  return (
    <>
      {!(text.open && focus) && !(active?.kind === "pdf" && !batch && !text.open && pdfViewerOnly) && (
        <TopBar
          active={active}
          writing={
            text.open
              ? {
                  id: text.drafts[0].id,
                  name: filename(text.drafts[0]),
                  close: closeText,
                  onRename: (title) => text.update(text.drafts[0].id, { title }),
                }
              : undefined
          }
          docs={docs}
          batch={batch}
          onAll={() => {
            setPdfExportForId(null);
            setAll(true);
          }}
          onSelect={select}
          onClose={remove}
          onRename={rename}
          onAdd={pick}
          onWrite={() => text.select()}
          light={light}
          toggleLight={toggleLight}
          onHelp={() => setHelp(true)}
        />
      )}
      {text.open ? (
        <Suspense fallback={<div className="stage">Opening text editor…</div>}>
          <TextEditor
            key={text.drafts[0].id}
            text={text}
            focus={focus}
            onFocus={setFocus}
            onNotice={showNotice}
          />
        </Suspense>
      ) : (
        workbench
      )}
      <input
        type="file"
        ref={input}
        multiple
        hidden
        accept=".html,.htm,.docx,.txt,.md,.markdown,text/plain,text/markdown,image/jpeg,image/png,image/webp,image/avif,application/pdf,.avif,.webp,.pdf,.mp3,.wav,.m4a,.ogg,.flac,.opus,.aac,.mp4,.m4v,.mov,.mkv,.webm,video/mp4,video/webm,video/quicktime,audio/mpeg,audio/wav,audio/flac,audio/mp4,audio/ogg,audio/webm"
        onChange={(e) => {
          add(Array.from(e.target.files ?? []));
          e.target.value = "";
        }}
      />
      {(active || text.open) && (
        <div className={dragging ? "drop-overlay on" : "drop-overlay"} aria-hidden={!dragging}>
          <Files size={36} />
          Drop to add files
        </div>
      )}
      {notice && (
        <div
          key={notice.id}
          role="status"
          aria-live="polite"
          className={notice.leaving ? "toast leaving" : "toast"}
        >
          {notice.error ? <CircleAlert /> : <Check />}
          <span>{notice.text}</span>
          <button className="icon" aria-label="Dismiss" onClick={dismissNotice}>
            <X />
          </button>
        </div>
      )}
      {help && (
        <ShortcutDialog
          context={text.open ? "writing" : active && !batch ? active.kind : "general"}
          onClose={() => setHelp(false)}
        />
      )}
      {hosted && <SpeedInsights />}
      {hosted && <Analytics />}
    </>
  );
}
