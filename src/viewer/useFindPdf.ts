import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { Util, type PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { clampRect, type PdfRect } from "./annot/types";

export interface FindMatch {
  page: number;
  rect: PdfRect;
  matchIndex: number;
}

interface PageTextRun {
  str: string;
  rect: PdfRect;
}

/** Lazy document-wide PDF text search with normalized upright match rectangles. */
export function useFindPdf(
  pdf: PDFDocumentProxy | undefined,
  onJumpToPage: (page: number) => void,
  covered?: ReadonlyMap<number, PdfRect[]>,
) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<{
    pdf: PDFDocumentProxy;
    query: string;
    covered?: ReadonlyMap<number, PdfRect[]>;
    hits: FindMatch[];
  }>();
  const ready = result && result.pdf === pdf && result.query === query && result.covered === covered;
  const matches = useMemo(() => ready ? result.hits : [], [ready, result]);
  const [activeIndex, setActiveIndex] = useState(0);
  const searching = !!(open && query.trim() && !ready);
  const cacheRef = useRef(new WeakMap<PDFDocumentProxy, Map<number, PageTextRun[]>>());
  const jump = useEffectEvent(onJumpToPage);

  const loadPageRuns = useCallback(async (pageNum: number): Promise<PageTextRun[]> => {
    if (!pdf) return [];
    let cache = cacheRef.current.get(pdf);
    if (!cache) {
      cache = new Map();
      cacheRef.current.set(pdf, cache);
    }
    const cached = cache.get(pageNum);
    if (cached) return cached;
    const page = await pdf.getPage(pageNum);
    const view = page.getViewport({ scale: 1 });
    const { items, styles } = await page.getTextContent();
    const runs: PageTextRun[] = [];
    for (const item of items) {
      if (!("str" in item) || !item.str) continue;
      const [a, b, c, d, x, y] = Util.transform(view.transform, item.transform);
      const size = Math.hypot(c, d) || Math.hypot(a, b) || 10;
      const style = styles[item.fontName];
      const ascent = Math.max(0.75, Math.min(1.0, style?.ascent || 0.85)) * size;
      const width = item.width > 0 ? item.width * page.userUnit : Math.max(size * 0.4, item.str.length * size * 0.5);
      const rect = clampRect(
        x / Math.max(1, view.width),
        (y - ascent) / Math.max(1, view.height),
        (x + width) / Math.max(1, view.width),
        (y + size * 0.25) / Math.max(1, view.height),
      );
      if (rect.w > 0 && rect.h > 0) runs.push({ str: item.str, rect });
    }
    cache.set(pageNum, runs);
    return runs;
  }, [pdf]);

  useEffect(() => {
    const trimmed = query.trim();
    if (!pdf || !open || !trimmed) return;
    let cancelled = false;
    const needle = trimmed.toLowerCase();
    const found: FindMatch[] = [];

    const timer = window.setTimeout(() => {
      void (async () => {
        for (let pageNum = 1; pageNum <= pdf.numPages; pageNum++) {
          if (cancelled) return;
          const runs = await loadPageRuns(pageNum).catch(() => []);
          if (cancelled) return;
          const masks = covered?.get(pageNum);
          for (const run of runs) {
            const r = run.rect;
            if (masks?.some((m) => r.x < m.x + m.w && r.x + r.w > m.x && r.y < m.y + m.h && r.y + r.h > m.y)) continue;
            const hay = run.str.toLowerCase();
            let from = 0;
            while (from <= hay.length - needle.length) {
              const pos = hay.indexOf(needle, from);
              if (pos < 0) break;
              const fracStart = pos / Math.max(1, run.str.length);
              const fracEnd = (pos + needle.length) / Math.max(1, run.str.length);
              found.push({
                page: pageNum,
                matchIndex: found.length,
                rect: clampRect(
                  run.rect.x + run.rect.w * fracStart,
                  run.rect.y,
                  run.rect.x + run.rect.w * fracEnd,
                  run.rect.y + run.rect.h,
                ),
              });
              from = pos + Math.max(1, needle.length);
            }
          }
        }
        if (cancelled) return;
        setResult({ pdf, query, covered, hits: found });
        setActiveIndex(0);
        if (found.length > 0) jump(found[0].page);
      })();
    }, 100);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, query, pdf, covered, loadPageRuns]);

  const go = useCallback((delta: number) => {
    if (!matches.length) return;
    const next = (activeIndex + delta + matches.length) % matches.length;
    setActiveIndex(next);
    onJumpToPage(matches[next].page);
  }, [activeIndex, matches, onJumpToPage]);

  const hitsByPage = useMemo(() => {
    const map = new Map<number, FindMatch[]>();
    for (const m of matches) {
      const list = map.get(m.page);
      if (list) list.push(m);
      else map.set(m.page, [m]);
    }
    return map;
  }, [matches]);

  const getPageTextRects = useCallback((pageNum: number): readonly PdfRect[] | undefined => {
    const cached = pdf && cacheRef.current.get(pdf)?.get(pageNum);
    return cached ? cached.map((r) => r.rect) : undefined;
  }, [pdf]);

  return {
    open,
    show: () => {
      setOpen(true);
      const input = document.querySelector<HTMLInputElement>(".reader-find-bar input");
      input?.focus();
      input?.select();
    },
    setOpen,
    query,
    setQuery,
    matches,
    activeIndex,
    searching,
    hitsByPage,
    next: () => go(1),
    prev: () => go(-1),
    close: () => {
      setOpen(false);
      setQuery("");
      setResult(undefined);
      setActiveIndex(0);
    },
    loadPageRuns,
    getPageTextRects,
  };
}
