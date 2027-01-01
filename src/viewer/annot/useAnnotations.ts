import { useCallback, useEffect, useRef, useState } from "react";
import type { PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { extractAnnotationsFromPdfJs, saveAnnotationsToPdf } from "./pdfIo";
import {
  HIGHLIGHT_COLORS,
  HIGHLIGHTER_WIDTHS,
  HIGHLIGHT_OPACITY,
  MAX_UNDO_STEPS,
  PEN_COLORS,
  PEN_WIDTHS,
  cloneAnnotation,
  computeBbox,
  formatPdfDate,
  type AnnotKind,
  type AnnotTool,
  type Annotation,
  type DockEdge,
  type MarkupKind,
  type PendingSelection,
  type UndoAction,
} from "./types";

function pushUndoStack(prev: UndoAction[], action: UndoAction): UndoAction[] {
  const next = prev.length >= MAX_UNDO_STEPS ? prev.slice(prev.length - MAX_UNDO_STEPS + 1) : prev.slice();
  next.push(action);
  return next;
}

function removeFromDeleted(map: Map<number, Annotation[]>, page: number, nm: string) {
  const list = map.get(page);
  if (!list) return;
  const idx = list.findIndex((a) => a.nm === nm);
  if (idx >= 0) {
    list.splice(idx, 1);
    if (!list.length) map.delete(page);
  }
}

export function useAnnotations(pdf: PDFDocumentProxy, file: File) {
  const [toolbarOpen, setToolbarOpen] = useState(false);
  const [barDock, setBarDock] = useState<DockEdge>("top");
  const [tool, setToolState] = useState<AnnotTool>("select");
  const [highlightColor, setHighlightColor] = useState<readonly [number, number, number]>(HIGHLIGHT_COLORS[0].rgb);
  const [penColor, setPenColor] = useState<readonly [number, number, number]>(PEN_COLORS[1].rgb);
  const [penWidthPt, setPenWidthPt] = useState<number>(PEN_WIDTHS[1].pt);
  const [highlighterWidthPt, setHighlighterWidthPt] = useState<number>(HIGHLIGHTER_WIDTHS[1].pt);
  const [selected, setSelected] = useState<{ page: number; id: number } | undefined>();
  const [pendingSelection, setPendingSelection] = useState<PendingSelection | undefined>();
  const [version, setVersion] = useState(0);
  const [dirty, setDirty] = useState(false);
  const [canUndo, setCanUndo] = useState(false);
  const [canRedo, setCanRedo] = useState(false);
  const [selectedAnnot, setSelectedAnnot] = useState<Annotation | undefined>();
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const [savedNotice, setSavedNotice] = useState(false);

  const pagesRef = useRef<Map<number, Annotation[]>>(new Map());
  const loadedPagesRef = useRef<Set<number>>(new Set());
  const deletedOriginalsRef = useRef<Map<number, Annotation[]>>(new Map());
  const modifiedBasePagesRef = useRef<Set<number>>(new Set());
  const undoRef = useRef<UndoAction[]>([]);
  const redoRef = useRef<UndoAction[]>([]);
  const nextIdRef = useRef(1);
  const savedNoticeTimerRef = useRef<number | undefined>(undefined);

  const syncDerivedState = useCallback((nextSelected?: { page: number; id: number }) => {
    setCanUndo(undoRef.current.length > 0);
    setCanRedo(redoRef.current.length > 0);
    if (nextSelected) {
      setSelectedAnnot(pagesRef.current.get(nextSelected.page)?.find((a) => a.id === nextSelected.id));
    } else {
      setSelectedAnnot(undefined);
    }
  }, []);

  const bump = useCallback(() => {
    setVersion((v) => v + 1);
  }, []);

  const allocId = useCallback(() => nextIdRef.current++, []);

  useEffect(() => () => {
    if (savedNoticeTimerRef.current !== undefined) window.clearTimeout(savedNoticeTimerRef.current);
  }, []);

  /** Lazily load existing annotations for a given 1-based page from PDF.js. */
  const ensurePageLoaded = useCallback(async (pageNum: number) => {
    if (loadedPagesRef.current.has(pageNum)) return;
    loadedPagesRef.current.add(pageNum);
    try {
      const page = await pdf.getPage(pageNum);
      const view = page.getViewport({ scale: 1 });
      const loaded = await extractAnnotationsFromPdfJs(page, view, allocId);
      if (loaded.length > 0) {
        const existing = pagesRef.current.get(pageNum) ?? [];
        // Keep any newly added user annotations on top of loaded ones.
        pagesRef.current.set(pageNum, [...loaded, ...existing]);
        bump();
      }
    } catch {
      loadedPagesRef.current.delete(pageNum);
    }
  }, [pdf, allocId, bump]);

  const recomputeBaseFlags = useCallback(() => {
    const next = new Set<number>();
    for (const page of deletedOriginalsRef.current.keys()) next.add(page);
    modifiedBasePagesRef.current = next;
  }, []);

  const recomputeDirty = useCallback(() => {
    if (deletedOriginalsRef.current.size > 0) {
      setDirty(true);
      return;
    }
    for (const list of pagesRef.current.values()) {
      if (list.some((a) => !a.inBaseRaster)) {
        setDirty(true);
        return;
      }
    }
    setDirty(false);
  }, []);

  const selectAnnot = useCallback((next: { page: number; id: number } | undefined) => {
    setSelected(next);
    setSelectedAnnot(next ? pagesRef.current.get(next.page)?.find((a) => a.id === next.id) : undefined);
  }, []);

  const setTool = useCallback((next: AnnotTool) => {
    setToolState(next);
    if (next !== "select") {
      selectAnnot(undefined);
      setPendingSelection(undefined);
    }
  }, [selectAnnot]);

  const toggleToolbar = useCallback(() => {
    setToolbarOpen((open) => {
      if (open) {
        setToolState("select");
        selectAnnot(undefined);
      }
      return !open;
    });
  }, [selectAnnot]);

  const activateToolAndBar = useCallback((next: AnnotTool) => {
    setToolbarOpen(true);
    setTool(next);
  }, [setTool]);

  const addAnnotation = useCallback((
    page: number,
    color: readonly [number, number, number],
    opacity: number,
    kind: AnnotKind,
    uprightPagePt: readonly [number, number],
  ): number => {
    const id = allocId();
    const annot: Annotation = {
      id,
      nm: `filesmith-${id}`,
      inBaseRaster: false,
      color: [color[0], color[1], color[2]],
      opacity,
      kind,
      modified: formatPdfDate(),
      bbox: computeBbox(kind, uprightPagePt),
    };
    const list = pagesRef.current.get(page) ?? [];
    pagesRef.current.set(page, [...list, annot]);
    undoRef.current = pushUndoStack(undoRef.current, { type: "add", page, annot: cloneAnnotation(annot) });
    redoRef.current = [];
    recomputeDirty();
    syncDerivedState(selected);
    bump();
    return id;
  }, [allocId, recomputeDirty, syncDerivedState, selected, bump]);

  const applyPendingMarkup = useCallback((kind: MarkupKind, color: readonly [number, number, number], uprightPagePt: readonly [number, number]) => {
    if (!pendingSelection || !pendingSelection.rects.length) return;
    if (kind === "Highlight") setHighlightColor(color);
    const id = addAnnotation(
      pendingSelection.page,
      color,
      kind === "Highlight" ? HIGHLIGHT_OPACITY : 1,
      { type: "markup", kind, rects: pendingSelection.rects },
      uprightPagePt,
    );
    selectAnnot({ page: pendingSelection.page, id });
    setPendingSelection(undefined);
    window.getSelection()?.removeAllRanges();
  }, [pendingSelection, addAnnotation, selectAnnot]);

  const removeByIds = useCallback((page: number, ids: readonly number[]) => {
    if (!ids.length) return;
    const list = pagesRef.current.get(page);
    if (!list) return;
    const nextList = list.slice();
    const actions: UndoAction[] = [];
    let nextSelected = selected;
    for (const id of ids) {
      const idx = nextList.findIndex((a) => a.id === id);
      if (idx < 0) continue;
      const [removed] = nextList.splice(idx, 1);
      if (removed.inBaseRaster) {
        const delList = deletedOriginalsRef.current.get(page) ?? [];
        if (!delList.some((d) => d.nm === removed.nm)) {
          delList.push(cloneAnnotation(removed));
          deletedOriginalsRef.current.set(page, delList);
        }
      }
      actions.push({ type: "remove", page, index: idx, annot: cloneAnnotation(removed) });
      if (nextSelected?.page === page && nextSelected.id === id) {
        nextSelected = undefined;
        setSelected(undefined);
      }
    }
    if (!actions.length) return;
    if (nextList.length) pagesRef.current.set(page, nextList);
    else pagesRef.current.delete(page);
    undoRef.current = pushUndoStack(
      undoRef.current,
      actions.length === 1 ? actions[0] : { type: "batch", actions },
    );
    redoRef.current = [];
    recomputeBaseFlags();
    recomputeDirty();
    syncDerivedState(nextSelected);
    bump();
  }, [selected, recomputeBaseFlags, recomputeDirty, syncDerivedState, bump]);

  const updateAnnotation = useCallback((
    page: number,
    id: number,
    color: readonly [number, number, number],
    newMarkupKind?: MarkupKind,
  ) => {
    const list = pagesRef.current.get(page);
    if (!list) return;
    const idx = list.findIndex((a) => a.id === id);
    if (idx < 0) return;
    const before = cloneAnnotation(list[idx]);
    const after = cloneAnnotation(list[idx]);
    after.color = [color[0], color[1], color[2]];
    after.modified = formatPdfDate();
    if (after.kind.type === "markup" && newMarkupKind) {
      after.kind.kind = newMarkupKind;
      after.opacity = newMarkupKind === "Highlight" ? HIGHLIGHT_OPACITY : 1;
    }
    if (after.inBaseRaster) {
      const delList = deletedOriginalsRef.current.get(page) ?? [];
      if (!delList.some((d) => d.nm === before.nm)) {
        delList.push(before);
        deletedOriginalsRef.current.set(page, delList);
      }
      after.inBaseRaster = false;
    }
    const nextList = list.slice();
    nextList[idx] = after;
    pagesRef.current.set(page, nextList);
    undoRef.current = pushUndoStack(undoRef.current, { type: "update", page, before, after: cloneAnnotation(after) });
    redoRef.current = [];
    recomputeBaseFlags();
    recomputeDirty();
    syncDerivedState(selected);
    bump();
  }, [selected, recomputeBaseFlags, recomputeDirty, syncDerivedState, bump]);

  const applyAction = useCallback((action: UndoAction, reverse: boolean) => {
    const run = (act: UndoAction) => {
      if (act.type === "batch") {
        const list = reverse ? act.actions.slice().reverse() : act.actions;
        for (const sub of list) run(sub);
        return;
      }
      const list = (pagesRef.current.get(act.page) ?? []).slice();
      if ((act.type === "add" && !reverse) || (act.type === "remove" && reverse)) {
        const cloned = cloneAnnotation(act.annot);
        if (cloned.inBaseRaster) removeFromDeleted(deletedOriginalsRef.current, act.page, cloned.nm);
        const pos = act.type === "remove" ? Math.min(act.index, list.length) : list.length;
        list.splice(pos, 0, cloned);
        pagesRef.current.set(act.page, list);
      } else if ((act.type === "add" && reverse) || (act.type === "remove" && !reverse)) {
        const idx = list.findIndex((a) => a.id === act.annot.id);
        if (idx >= 0) {
          const [removed] = list.splice(idx, 1);
          if (removed.inBaseRaster) {
            const del = deletedOriginalsRef.current.get(act.page) ?? [];
            if (!del.some((d) => d.nm === removed.nm)) {
              del.push(cloneAnnotation(removed));
              deletedOriginalsRef.current.set(act.page, del);
            }
          }
          if (list.length) pagesRef.current.set(act.page, list);
          else pagesRef.current.delete(act.page);
        }
      } else if (act.type === "update") {
        const target = cloneAnnotation(reverse ? act.before : act.after);
        const idx = list.findIndex((a) => a.id === target.id);
        if (idx >= 0) {
          list[idx] = target;
          pagesRef.current.set(act.page, list);
          if (reverse && act.before.inBaseRaster) {
            removeFromDeleted(deletedOriginalsRef.current, act.page, act.before.nm);
          } else if (!reverse && act.before.inBaseRaster) {
            const del = deletedOriginalsRef.current.get(act.page) ?? [];
            if (!del.some((d) => d.nm === act.before.nm)) {
              del.push(cloneAnnotation(act.before));
              deletedOriginalsRef.current.set(act.page, del);
            }
          }
        }
      }
    };
    run(action);
    setSelected(undefined);
    recomputeBaseFlags();
    recomputeDirty();
    syncDerivedState(undefined);
    bump();
  }, [recomputeBaseFlags, recomputeDirty, syncDerivedState, bump]);

  const undo = useCallback(() => {
    const action = undoRef.current.pop();
    if (!action) return false;
    redoRef.current.push(action);
    applyAction(action, true);
    return true;
  }, [applyAction]);

  const redo = useCallback(() => {
    const action = redoRef.current.pop();
    if (!action) return false;
    undoRef.current.push(action);
    applyAction(action, false);
    return true;
  }, [applyAction]);

  const getPageAnnotations = useCallback((pageNum: number): readonly Annotation[] => {
    return pagesRef.current.get(pageNum) ?? [];
  }, []);

  const isPageBaseModified = useCallback((pageNum: number): boolean => {
    return modifiedBasePagesRef.current.has(pageNum);
  }, []);

  const annotatedPages = useCallback((): Set<number> => {
    const set = new Set<number>();
    for (const [page, list] of pagesRef.current) {
      if (list.length > 0) set.add(page);
    }
    return set;
  }, []);

  const saveAnnotatedPdf = useCallback(async () => {
    if (saving) return;
    setSaving(true);
    setSaveError("");
    try {
      const sourceBytes = new Uint8Array(await file.arrayBuffer());
      const outBytes = await saveAnnotationsToPdf(sourceBytes, pagesRef.current, deletedOriginalsRef.current);
      const blob = new Blob([outBytes as BlobPart], { type: "application/pdf" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = file.name;
      document.body.appendChild(a);
      a.click();
      a.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
      setSavedNotice(true);
      if (savedNoticeTimerRef.current !== undefined) window.clearTimeout(savedNoticeTimerRef.current);
      savedNoticeTimerRef.current = window.setTimeout(() => setSavedNotice(false), 1800);
    } catch (reason) {
      setSaveError(reason instanceof Error ? reason.message : "Couldn’t save annotated PDF.");
    } finally {
      setSaving(false);
    }
  }, [file, saving]);

  return {
    toolbarOpen,
    barDock,
    setBarDock,
    tool,
    setTool,
    toggleToolbar,
    activateToolAndBar,
    highlightColor,
    setHighlightColor,
    penColor,
    setPenColor,
    penWidthPt,
    setPenWidthPt,
    highlighterWidthPt,
    setHighlighterWidthPt,
    selected,
    setSelected: selectAnnot,
    selectedAnnot,
    pendingSelection,
    setPendingSelection,
    version,
    dirty,
    saving,
    saveError,
    dismissSaveError: () => setSaveError(""),
    savedNotice,
    canUndo,
    canRedo,
    ensurePageLoaded,
    addAnnotation,
    applyPendingMarkup,
    removeByIds,
    updateAnnotation,
    undo,
    redo,
    getPageAnnotations,
    isPageBaseModified,
    annotatedPages,
    saveAnnotatedPdf,
  };
}

export type AnnotationsApi = ReturnType<typeof useAnnotations>;
