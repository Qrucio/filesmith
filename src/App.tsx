import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { TopBar } from "./components/TopBar";
import { EmptyState } from "./components/EmptyState";
import { Specimen } from "./components/Specimen";
import { Instrument } from "./components/Instrument";
import { Batch } from "./components/Batch";
import { useWorkbench } from "./state/useWorkbench";
import { bytes, deltaPct, parseSize } from "./lib/format";
import { renderPdf } from "./lib/pdf";
import { verdictLabel } from "./lib/image";
import type { Doc, Format } from "./lib/types";

export default function App() {
  const wb = useWorkbench();
  const [view, setView] = useState<"bench" | "all">("bench");
  const [loupe, setLoupe] = useState(false);
  const [diff, setDiff] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [receipt, setReceipt] = useState<{ id: string; text: string } | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const demoRan = useRef(false);

  const formats = useMemo<Format[]>(() => {
    const c = document.createElement("canvas");
    const avif = c.toDataURL("image/avif").startsWith("data:image/avif");
    return avif ? ["jpeg", "webp", "png", "avif"] : ["jpeg", "webp", "png"];
  }, []);

  const active = wb.active;
  const totalSize = wb.docs.reduce((n, d) => n + (d.measure?.bytes ?? d.size), 0);

  const pick = () => inputRef.current?.click();

  const loadSamples = useCallback(
    async (names: string[], limit?: number) => {
      const files = await Promise.all(
        names.map(async (name) => {
          const res = await fetch(`/samples/${name}`);
          const blob = await res.blob();
          const mime = name.endsWith(".pdf")
            ? "application/pdf"
            : name.endsWith(".png")
              ? "image/png"
              : name.endsWith(".webp")
                ? "image/webp"
                : name.endsWith(".avif")
                  ? "image/avif"
                  : blob.type || "image/jpeg";
          return new File([blob], name, { type: mime });
        }),
      );
      await wb.addFiles(files, limit ? { ceiling: limit } : undefined);
    },
    [wb],
  );

  /* demo hooks, so the app can be opened at a given state */
  useEffect(() => {
    if (demoRan.current) return;
    const p = new URLSearchParams(window.location.search);
    if (!p.has("demo")) return;
    demoRan.current = true;
    const limit = parseSize(p.get("limit") ?? "") ?? undefined;
    const names = ["fjord-export.png", "ridge-camera.jpg", "scan-pack.pdf", "photo-1018.jpg"];
    if (p.get("demo") === "batch") setView("all");
    loadSamples(p.get("demo") === "batch" ? names : ["fjord-export.png"], limit);
    if (p.get("loupe") === "1") setLoupe(true);
  }, [loadSamples]);

  const save = useCallback(async (doc: Doc) => {
    /* pdf: render every page at the chosen resolution and rebuild the file */
    if (doc.kind === "pdf" && doc.file) {
      setReceipt({ id: doc.id, text: "rendering pages at " + doc.settings.dpi + " DPI" });
      try {
        const blob = await renderPdf(doc.file, doc.settings.dpi, doc.settings.quality, (d, t) =>
          setReceipt({ id: doc.id, text: `rendering page ${d} of ${t}` }),
        );
        triggerDownload(blob, outputName(doc));
        setReceipt({
          id: doc.id,
          text: `${outputName(doc)} · ${bytes(doc.size)} → ${bytes(blob.size)} · ${doc.settings.dpi} DPI · ${Math.max(
            0,
            Math.round(100 - (blob.size / doc.size) * 100),
          )}% smaller`,
        });
      } catch {
        setReceipt({ id: doc.id, text: "render failed, try a lower DPI" });
      }
      return;
    }

    const url = doc.measure?.url;
    if (!url) return;
    const name = outputName(doc);
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.click();
    const pct = deltaPct(doc.size, doc.measure!.bytes);
    const limit = doc.settings.ceiling ? `, fits under ${bytes(doc.settings.ceiling)}` : "";
    setReceipt({
      id: doc.id,
      text: `${name} · ${bytes(doc.size)} → ${bytes(doc.measure!.bytes)} · ${pct}% smaller · ${verdictLabel(
        doc.measure!.verdict,
      )}${limit}`,
    });
  }, []);

  const copy = useCallback(async (doc: Doc) => {
    const url = doc.measure?.url;
    if (!url) return;
    try {
      const blob = await (await fetch(url)).blob();
      const bmp = await createImageBitmap(blob);
      const c = document.createElement("canvas");
      c.width = bmp.width;
      c.height = bmp.height;
      c.getContext("2d")!.drawImage(bmp, 0, 0);
      const png = await new Promise<Blob | null>((r) => c.toBlob(r, "image/png"));
      if (!png) return;
      await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
      setReceipt({ id: doc.id, text: `copied to the clipboard · ${bytes(doc.measure!.bytes)} · ready to paste` });
    } catch {
      setReceipt({ id: doc.id, text: "clipboard blocked, use Save instead" });
    }
  }, []);

  useEffect(() => {
    if (!receipt) return;
    const t = window.setTimeout(() => setReceipt(null), 6000);
    return () => window.clearTimeout(t);
  }, [receipt]);

  /* window drop and paste */
  useEffect(() => {
    const over = (e: DragEvent) => {
      e.preventDefault();
      if (e.dataTransfer?.types.includes("Files")) setDragging(true);
    };
    const leave = (e: DragEvent) => {
      if (!e.relatedTarget) setDragging(false);
    };
    const drop = (e: DragEvent) => {
      e.preventDefault();
      setDragging(false);
      const files = Array.from(e.dataTransfer?.files ?? []);
      if (files.length) {
        if (files.length > 2) setView("all");
        wb.addFiles(files);
      }
    };
    const paste = (e: ClipboardEvent) => {
      const files = Array.from(e.clipboardData?.files ?? []);
      if (files.length) wb.addFiles(files);
    };
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    window.addEventListener("paste", paste);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
      window.removeEventListener("paste", paste);
    };
  }, [wb]);

  /* shortcuts */
  useEffect(() => {
    const meta = (e: KeyboardEvent) => !(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement);
    const down = (e: KeyboardEvent) => {
      if (!meta(e)) return;
      if (e.key === " ") {
        e.preventDefault();
        setDiff(true);
      }
      if (e.key.toLowerCase() === "l") setLoupe((v) => !v);
      if (e.key === "Enter" && wb.active) save(wb.active);
      if (e.key.toLowerCase() === "c" && (e.metaKey || e.ctrlKey) && wb.active && wb.active.measure?.url) {
        e.preventDefault();
        copy(wb.active);
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const i = wb.docs.findIndex((d) => d.id === wb.active?.id);
        const next = wb.docs[i + (e.key === "ArrowDown" ? 1 : -1)];
        if (next) wb.setActiveId(next.id);
      }
    };
    const up = (e: KeyboardEvent) => {
      if (e.key === " ") setDiff(false);
    };
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
    };
  }, [wb, save, copy]);

  return (
    <div className="flex h-full flex-col overflow-hidden bg-paper">
      <TopBar
        docs={wb.docs}
        activeId={wb.active?.id ?? null}
        onSelect={(id) => {
          wb.setActiveId(id);
          setView("bench");
        }}
        onClose={wb.remove}
        onAdd={pick}
        view={view}
        setView={setView}
        totalSize={totalSize}
      />

      {wb.docs.length === 0 ? (
        <EmptyState
          onOpen={pick}
          onSample={(file) => loadSamples([file])}
          onPickConstraint={(b) => loadSamples(["fjord-export.png"], b)}
        />
      ) : view === "bench" && active ? (
        <div className="flex min-h-0 flex-1">
          <Specimen doc={active} loupe={loupe} onToggleLoupe={() => setLoupe((v) => !v)} diff={diff} />
          <Instrument
            doc={active}
            formatOptions={formats}
            onChange={(patch) => wb.update(active.id, patch)}
            onSave={() => save(active)}
            onCopy={() => copy(active)}
            onClose={() => wb.remove(active.id)}
            receipt={receipt?.id === active.id ? receipt.text : null}
          />
        </div>
      ) : (
        <Batch
          docs={wb.docs}
          activeId={wb.active?.id ?? null}
          baseline={wb.baseline}
          onAll={wb.updateAll}
          onSelect={(id) => {
            wb.setActiveId(id);
            setView("bench");
          }}
          onSaveAll={() => wb.docs.forEach((d) => save(d))}
          onAdd={pick}
        />
      )}

      <input
        ref={inputRef}
        type="file"
        multiple
        accept="image/*,application/pdf"
        className="hidden"
        onChange={(e) => {
          const files = Array.from(e.target.files ?? []);
          if (files.length > 2) setView("all");
          wb.addFiles(files);
          e.target.value = "";
        }}
      />

      {dragging && (
        <div className="pointer-events-none fixed inset-0 z-50 flex items-center justify-center bg-paper/80 backdrop-blur-[1px]">
          <div className="rounded-[10px] border border-dashed border-line-strong px-10 py-8">
            <p className="text-[14px] text-ink">Drop to add</p>
            <p className="mt-1 text-[14px] text-ink-3">images and PDFs</p>
          </div>
        </div>
      )}

      {wb.queue && wb.queue.total > 1 && (
        <div className="pointer-events-none fixed bottom-5 left-5 z-40 rounded-[6px] border border-line bg-raise px-3 py-2">
          <span className="num text-[12px] text-ink-2">
            reading {wb.queue.done} of {wb.queue.total}
          </span>
        </div>
      )}
    </div>
  );
}

function triggerDownload(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 4000);
}

function outputName(doc: Doc) {
  const base = doc.name.replace(/\.[^.]+$/, "");
  if (doc.kind === "pdf") return `${base}.optimized.pdf`;
  const ext = doc.settings.format === "jpeg" ? "jpg" : doc.settings.format;
  return `${base}.optimized.${ext}`;
}
