import { useCallback, useEffect, useRef, useState } from "react";
import { buildCurve, findKnee, guessFormat, measure, outputSize } from "../lib/image";
import { pageCost, pdfBytesFromCost, inspectPdf, type PdfInfo } from "../lib/pdf";
import { MB } from "../lib/format";
import type { Doc, Format, Measure, Settings } from "../lib/types";

export const DEFAULT_SETTINGS: Settings = {
  format: "jpeg",
  ceiling: null,
  quality: 0.78,
  maxEdge: null,
  dpi: 150,
  pinned: false,
  stripMeta: true,
};

let seq = 0;
const nextId = () => `d${++seq}`;

export function useWorkbench() {
  const [docs, setDocs] = useState<Doc[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [baseline, setBaseline] = useState<Settings>(DEFAULT_SETTINGS);
  const [queue, setQueue] = useState<{ done: number; total: number } | null>(null);
  const tokens = useRef(new Map<string, number>());
  const chain = useRef<Promise<void>>(Promise.resolve());
  const pdfInfo = useRef(new Map<string, PdfInfo>());
  const pdfCost = useRef(new Map<string, number>());

  const patch = useCallback((id: string, next: Partial<Doc>) => {
    setDocs((list) => list.map((d) => (d.id === id ? { ...d, ...next } : d)));
  }, []);

  const runMeasure = useCallback(
    (doc: Doc) => {
      const token = (tokens.current.get(doc.id) ?? 0) + 1;
      tokens.current.set(doc.id, token);

      const job = chain.current.then(async () => {
        if (tokens.current.get(doc.id) !== token) return;
        try {
          if (doc.kind === "pdf") {
            const info = pdfInfo.current.get(doc.id);
            if (!info || !doc.file) return;

            /* price one page once, then scale it; a real page beats a guess */
            let cost = pdfCost.current.get(doc.id);
            if (cost == null) {
              cost = await pageCost(doc.file, 150, 0.75);
              pdfCost.current.set(doc.id, cost);
              if (tokens.current.get(doc.id) !== token) return;
            }
            const sizeAt = (d: number) => pdfBytesFromCost(cost, info.pages, d, doc.settings.quality);

            let dpi = doc.settings.dpi;
            const ceiling = doc.settings.ceiling;
            if (ceiling) {
              /* the biggest rung still inside the limit */
              for (let d = 300; d >= 72; d -= 6) {
                if (sizeAt(d) <= ceiling) {
                  dpi = d;
                  break;
                }
              }
            }
            const bytes = sizeAt(dpi);
            const lean = bytes >= doc.size && dpi === doc.settings.dpi && !ceiling;
            const m: Measure = {
              bytes: lean ? doc.size : bytes,
              quality: dpi / 300,
              width: info.width,
              height: info.height,
              verdict: lean ? "indistinguishable" : dpi >= 200 ? "indistinguishable" : dpi >= 120 ? "softened" : "artifacted",
              psnr: dpi,
              dpi,
              pageCost: cost,
              estimated: !lean,
              state: lean ? "exempt" : "measured",
            };
            patch(doc.id, { measure: m });
            return;
          }
          if (!doc.bitmap) return;

          /* already inside the limit and nothing asked of it: leave it alone */
          const untouched =
            doc.settings.format === doc.sourceFormat &&
            !doc.settings.maxEdge &&
            (!doc.settings.ceiling || doc.size <= doc.settings.ceiling);
          if (untouched && doc.settings.ceiling) {
            patch(doc.id, {
              measure: {
                bytes: doc.size,
                quality: 1,
                width: doc.width,
                height: doc.height,
                verdict: "indistinguishable",
                psnr: 99,
                state: "exempt",
              },
            });
            return;
          }
          const out = await measure(doc.bitmap, doc.settings, doc.curve);
          if (tokens.current.get(doc.id) !== token) return;
          const m: Measure = {
            bytes: out.bytes,
            quality: out.quality,
            width: out.width,
            height: out.height,
            verdict: out.verdict,
            psnr: out.psnr,
            state: out.blockedReason ? "blocked" : "measured",
            blockedReason: out.blockedReason,
            url: URL.createObjectURL(out.blob),
          };
          patch(doc.id, { measure: m });
        } catch (err) {
          console.error(err);
          patch(doc.id, { measure: { ...(doc.measure as Measure), state: "idle" } });
        }
      });

      chain.current = job.catch(() => undefined);
    },
    [patch],
  );

  const addFiles = useCallback(
    async (files: File[], override?: Partial<Settings>) => {
      const incoming = files.filter((f) => /^image\//.test(f.type) || f.type === "application/pdf");
      if (!incoming.length) return;
      const seed = { ...baseline, ...override };
      if (override) setBaseline((b) => ({ ...b, ...override }));

      const shells: Doc[] = incoming.map((file) => ({
        id: nextId(),
        name: file.name,
        size: file.size,
        kind: file.type === "application/pdf" ? "pdf" : "image",
        width: 0,
        height: 0,
        url: URL.createObjectURL(file),
        file,
        settings: { ...seed },
        measure: {
          bytes: file.size,
          quality: seed.quality,
          width: 0,
          height: 0,
          verdict: "indistinguishable",
          psnr: 0,
          state: "estimating",
        },
      }));

      /* every row exists at once. the numbers fill in behind them. */
      setDocs((list) => [...list, ...shells]);
      setActiveId((cur) => cur ?? shells[0].id);
      setQueue({ done: 0, total: shells.length });

      await Promise.all(
        shells.map(async (shell, i) => {
          const file = incoming[i];
          try {
            if (shell.kind === "pdf") {
              const info = await inspectPdf(file);
              pdfInfo.current.set(shell.id, info);
              patch(shell.id, {
                width: info.width,
                height: info.height,
                pages: info.pages,
                thumb: info.thumb,
                settings: { ...seed, format: "jpeg" },
              });
            } else {
              const bitmap = await createImageBitmap(file);
              const format = await guessFormat(bitmap);
              patch(shell.id, {
                bitmap,
                width: bitmap.width,
                height: bitmap.height,
                sourceFormat: format,
                settings: { ...seed, format },
              });
              const [curve, knee] = [await buildCurve(bitmap, format, seed.maxEdge), await findKnee(bitmap, format)];
              patch(shell.id, { curve, settings: { ...seed, format, quality: knee } });
            }
          } catch (err) {
            console.error(err);
          }
          setQueue((q) => (q ? { ...q, done: q.done + 1 } : q));
        }),
      );
      setQueue(null);
    },
    [baseline, patch],
  );

  /* remeasure when settings change, with a short settle so dragging is smooth */
  const lastKey = useRef(new Map<string, string>());
  const timers = useRef(new Map<string, number>());
  useEffect(() => {
    for (const doc of docs) {
      /* width and page count are part of the key so a pdf re-measures the
         moment inspection lands, not only when a setting changes */
      const key = JSON.stringify([doc.settings, doc.kind, doc.width, doc.pages ?? 0]);
      if (lastKey.current.get(doc.id) === key) continue;
      lastKey.current.set(doc.id, key);
      if (!doc.bitmap && doc.kind === "image") continue;
      const prev = timers.current.get(doc.id);
      if (prev) window.clearTimeout(prev);
      patch(doc.id, { measure: doc.measure ? { ...doc.measure, state: "estimating" } : doc.measure });
      timers.current.set(
        doc.id,
        window.setTimeout(() => runMeasure(doc), 160),
      );
    }
  }, [docs, patch, runMeasure]);

  useEffect(() => {
    const map = timers.current;
    return () => {
      for (const t of map.values()) window.clearTimeout(t);
    };
  }, []);

  const update = useCallback(
    (id: string, next: Partial<Settings>) => {
      setDocs((list) =>
        list.map((d) => (d.id === id ? { ...d, settings: { ...d.settings, ...next }, } : d)),
      );
    },
    [],
  );

  const updateAll = useCallback(
    (next: Partial<Settings>) => {
      setBaseline((b) => ({ ...b, ...next }));
      setDocs((list) =>
        list.map((d) => (d.settings.pinned ? d : { ...d, settings: { ...d.settings, ...next } })),
      );
    },
    [],
  );

  const remove = useCallback((id: string) => {
    setDocs((list) => list.filter((d) => d.id !== id));
    setActiveId((cur) => (cur === id ? null : cur));
  }, []);

  const clear = useCallback(() => {
    setDocs([]);
    setActiveId(null);
    setBaseline(DEFAULT_SETTINGS);
  }, []);

  const bench = docs.find((d) => d.id === activeId) ?? null;
  const active = docs.find((d) => d.id === activeId) ?? docs[0] ?? null;
  const measuring = docs.filter((d) => !d.measure || d.measure.state === "estimating").length;

  return {
    docs,
    active,
    bench,
    baseline,
    setActiveId,
    addFiles,
    update,
    updateAll,
    remove,
    clear,
    queue,
    measuring,
  };
}

export const CEILINGS = [
  { label: "500 KB", bytes: Math.round(0.5 * MB), note: "portals, ID scans" },
  { label: "1 MB", bytes: 1 * MB, note: "forms, applications" },
  { label: "5 MB", bytes: 5 * MB, note: "most uploads" },
  { label: "25 MB", bytes: 25 * MB, note: "email" },
];

export { outputSize };
export type { Format };
