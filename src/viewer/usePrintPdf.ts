import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { AnnotationMode, type PDFDocumentProxy, type PDFPageProxy, type RenderTask } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "../lib/canvas-limits";
import { renderAnnotationsToCanvas } from "./annot/pdfIo";
import type { Annotation } from "./annot/types";

// Match PDF.js's default print resolution while staying inside canvas limits.
const PRINT_DPI = 150;
const STATUS_DELAY_MS = 250;

export interface PrintPage {
  number: number;
  url: string;
  widthPt: number;
  heightPt: number;
  pageName?: string;
}

export interface PrintProgress {
  done: number;
  total: number;
}

function roundPt(value: number) {
  return Math.round(value * 100) / 100;
}

function pageRuleKey(widthPt: number, heightPt: number) {
  return `p-${Math.round(widthPt)}x${Math.round(heightPt)}`;
}

function revokeAll(urls: string[]) {
  for (const url of urls) URL.revokeObjectURL(url);
}

function buildPageCss(pages: PrintPage[]) {
  if (!pages.length) return "";
  const rules = new Map<string, { widthPt: number; heightPt: number }>();
  for (const page of pages) {
    const key = pageRuleKey(page.widthPt, page.heightPt);
    if (!rules.has(key)) rules.set(key, { widthPt: page.widthPt, heightPt: page.heightPt });
  }
  if (rules.size === 1) {
    const [{ widthPt, heightPt }] = rules.values();
    return `@page { size: ${widthPt}pt ${heightPt}pt; margin: 0; }`;
  }
  return Array.from(rules, ([key, { widthPt, heightPt }]) =>
    `@page ${key} { size: ${widthPt}pt ${heightPt}pt; margin: 0; }`).join("\n");
}

function canvasToPngBlob(canvas: HTMLCanvasElement, signal: AbortSignal) {
  return new Promise<Blob>((resolve, reject) => {
    if (signal.aborted) {
      reject(signal.reason);
      return;
    }
    canvas.toBlob((blob) => {
      if (signal.aborted) reject(signal.reason);
      else if (blob) resolve(blob);
      else reject(new Error("Couldn’t render a page for printing."));
    }, "image/png");
  });
}

export interface PrintOptions {
  paintEdits?: (ctx: CanvasRenderingContext2D, page: PDFPageProxy, viewport: ReturnType<PDFPageProxy["getViewport"]>) => Promise<void>;
  getPageAnnotations?: (pageNumber: number) => readonly Annotation[];
  isPageBaseModified?: (pageNumber: number) => boolean;
}

export function usePrintPdf(pdf: PDFDocumentProxy | undefined, options: PrintOptions = {}) {
  const { paintEdits, getPageAnnotations, isPageBaseModified } = options;
  const containerRef = useRef<HTMLDivElement>(null);
  const controllerRef = useRef<AbortController | null>(null);
  const urlsRef = useRef<string[]>([]);
  const timerRef = useRef<number | undefined>(undefined);
  const [pages, setPages] = useState<PrintPage[]>([]);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<PrintProgress>();
  const [error, setError] = useState("");

  const clearTimer = useCallback(() => {
    if (timerRef.current !== undefined) {
      window.clearTimeout(timerRef.current);
      timerRef.current = undefined;
    }
  }, []);

  const clearPages = useCallback(() => {
    revokeAll(urlsRef.current);
    urlsRef.current = [];
    setPages([]);
  }, []);

  const dismissError = useCallback(() => setError(""), []);

  const cancel = useCallback(() => {
    controllerRef.current?.abort();
  }, []);

  const start = useCallback(async () => {
    if (!pdf || controllerRef.current) return;
    clearTimer();
    clearPages();
    setError("");
    setBusy(true);

    const controller = new AbortController();
    controllerRef.current = controller;
    const { signal } = controller;
    const createdUrls: string[] = [];
    const canvas = document.createElement("canvas");
    let task: RenderTask | undefined;
    const onAbort = () => task?.cancel();
    signal.addEventListener("abort", onAbort, { once: true });

    const total = pdf.numPages;
    let renderedCount = 0;
    timerRef.current = window.setTimeout(() => {
      timerRef.current = undefined;
      if (!signal.aborted) setProgress({ done: renderedCount, total });
    }, STATUS_DELAY_MS);

    try {
      const rendered: PrintPage[] = [];
      for (let number = 1; number <= total; number++) {
        signal.throwIfAborted();
        const page = await pdf.getPage(number);
        signal.throwIfAborted();
        const base = page.getViewport({ scale: 1 });
        const widthPt = roundPt(base.width);
        const heightPt = roundPt(base.height);
        const scale = canvasScale(base.width, base.height, PRINT_DPI / 72);
        const viewport = page.getViewport({ scale });
        canvas.width = Math.max(1, Math.round(viewport.width));
        canvas.height = Math.max(1, Math.round(viewport.height));
        const baseModified = isPageBaseModified?.(number) ?? false;
        const pageAnnots = getPageAnnotations?.(number) ?? [];
        const overlayAnnots = baseModified ? pageAnnots : pageAnnots.filter((a) => !a.inBaseRaster);
        task = page.render({
          canvas,
          viewport,
          intent: "print",
          background: "#fff",
          ...(baseModified ? { annotationMode: AnnotationMode.DISABLE } : {}),
        });
        await task.promise;
        task = undefined;
        signal.throwIfAborted();
        if (overlayAnnots.length > 0) {
          const ctx = canvas.getContext("2d");
          if (ctx) {
            renderAnnotationsToCanvas(ctx, overlayAnnots, canvas.width, canvas.height, 0, [base.width, base.height]);
          }
        }
        if (paintEdits) {
          const ctx = canvas.getContext("2d");
          if (!ctx) throw new Error("Unable to open a drawing surface.");
          await paintEdits(ctx, page, viewport);
        }
        const blob = await canvasToPngBlob(canvas, signal);
        const url = URL.createObjectURL(blob);
        createdUrls.push(url);
        rendered.push({ number, url, widthPt, heightPt });
        renderedCount = number;
        if (timerRef.current === undefined) setProgress({ done: number, total });
      }

      const sizes = new Set(rendered.map((page) => pageRuleKey(page.widthPt, page.heightPt)));
      const mixed = sizes.size > 1;
      const prepared = mixed
        ? rendered.map((page) => ({ ...page, pageName: pageRuleKey(page.widthPt, page.heightPt) }))
        : rendered;

      clearTimer();
      urlsRef.current = createdUrls;
      flushSync(() => {
        setPages(prepared);
        setProgress(undefined);
      });

      const images = containerRef.current?.querySelectorAll("img");
      if (images?.length !== total) throw new Error("Missing pages in print preview.");
      await Promise.all(Array.from(images, async (image, index) => {
        try {
          await image.decode();
        } catch {
          throw new Error(`Couldn’t prepare page ${index + 1} for printing.`);
        }
      }));
      signal.throwIfAborted();
      window.print();
    } catch (reason) {
      if (urlsRef.current === createdUrls) urlsRef.current = [];
      revokeAll(createdUrls);
      setPages([]);
      if (!signal.aborted) {
        setError(reason instanceof Error ? reason.message : "Couldn’t prepare this PDF for printing.");
      }
    } finally {
      signal.removeEventListener("abort", onAbort);
      task?.cancel();
      canvas.width = canvas.height = 0;
      clearTimer();
      if (controllerRef.current === controller) {
        controllerRef.current = null;
        setProgress(undefined);
        setBusy(false);
      }
    }
  }, [pdf, paintEdits, clearTimer, clearPages, getPageAnnotations, isPageBaseModified]);

  useEffect(() => {
    const onAfterPrint = () => clearPages();
    window.addEventListener("afterprint", onAfterPrint);
    return () => {
      window.removeEventListener("afterprint", onAfterPrint);
      controllerRef.current?.abort();
      clearTimer();
      revokeAll(urlsRef.current);
      urlsRef.current = [];
    };
  }, [pdf, clearPages, clearTimer]);

  const pageCss = useMemo(() => buildPageCss(pages), [pages]);

  return { containerRef, pages, pageCss, busy, progress, error, start, cancel, dismissError };
}
