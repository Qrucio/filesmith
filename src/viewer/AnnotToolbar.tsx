import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  Eraser,
  GripHorizontal,
  Highlighter,
  MousePointer2,
  PenLine,
  Redo2,
  Strikethrough,
  Trash2,
  Underline,
  Undo2,
  X,
} from "lucide-react";
import {
  DOCK_EDGES,
  HIGHLIGHT_COLORS,
  HIGHLIGHTER_WIDTHS,
  PEN_COLORS,
  PEN_WIDTHS,
  colorToHex,
  colorsEqual,
  type AnnotTool,
  type Annotation,
  type DockEdge,
  type MarkupKind,
} from "./annot/types";

const BAR_THICKNESS = 42;
const BAR_INSET = 14;
const BAR_DRAG_THRESHOLD = 6;
const BAR_COLLAPSE_THRESHOLD = 14;
const BAR_SNAP_HYSTERESIS = 0.80;
const FLICK_PROJECTION_SECS = 0.14;

/** Exact desktop dock center calculation matching desktop/src/pdf_annot/ui.rs. */
function dockCenter(dock: DockEdge, stageW: number, stageH: number): [number, number] {
  const half = BAR_THICKNESS * 0.5;
  switch (dock) {
    case "top":
      return [stageW * 0.5, BAR_INSET + half];
    case "bottom":
      return [stageW * 0.5, Math.max(BAR_INSET + half, stageH - BAR_INSET - half)];
    case "left":
      return [BAR_INSET + half, stageH * 0.5];
    case "right":
      return [Math.max(BAR_INSET + half, stageW - BAR_INSET - half), stageH * 0.5];
  }
}

/** Exact desktop edge-band + hysteresis logic matching desktop/src/pdf_annot/ui.rs. */
function nearestDockEdge(
  center: readonly [number, number],
  stageW: number,
  stageH: number,
  current: DockEdge,
): DockEdge {
  const sw = Math.max(1, stageW);
  const sh = Math.max(1, stageH);
  const nx = Math.max(0, Math.min(1, center[0] / sw));
  const ny = Math.max(0, Math.min(1, center[1] / sh));

  const inTop = ny <= 0.22;
  const inBottom = ny >= 0.78;
  const inLeft = nx <= 0.20;
  const inRight = nx >= 0.80;
  if (inTop && !inBottom && !inLeft && !inRight) return "top";
  if (inBottom && !inTop && !inLeft && !inRight) return "bottom";
  if (inLeft && !inRight && !inTop && !inBottom) return "left";
  if (inRight && !inLeft && !inTop && !inBottom) return "right";

  let best = current;
  let bestScore = Infinity;
  for (const edge of DOCK_EDGES) {
    const a = dockCenter(edge, sw, sh);
    let score = Math.hypot((center[0] - a[0]) / sw, (center[1] - a[1]) / sh);
    if (edge === current) score *= BAR_SNAP_HYSTERESIS;
    if (score < bestScore) {
      bestScore = score;
      best = edge;
    }
  }
  return best;
}

interface DragSession {
  pointerId: number;
  originDock: DockEdge;
  startClientX: number;
  startClientY: number;
  startCenter: [number, number];
  grabOffset: [number, number];
  hostLeft: number;
  hostTop: number;
  railW: number;
  stageW: number;
  stageH: number;
  stripSize: [number, number];
  currentAnchor: [number, number];
  velocity: [number, number];
  lastTime: number;
  started: boolean;
  collapsed: boolean;
  snapTarget: DockEdge;
}

interface DragView {
  anchorX: number;
  anchorY: number;
  width: number;
  height: number;
  offsetX: number;
  offsetY: number;
  collapsed: boolean;
  snapTarget: DockEdge;
  originDock: DockEdge;
  stripSize: [number, number];
}

interface ToolbarProps {
  dock: DockEdge;
  onDockChange: (dock: DockEdge) => void;
  tool: AnnotTool;
  onToolChange: (tool: AnnotTool) => void;
  highlightColor: readonly [number, number, number];
  onHighlightColorChange: (rgb: readonly [number, number, number]) => void;
  penColor: readonly [number, number, number];
  onPenColorChange: (rgb: readonly [number, number, number]) => void;
  penWidthPt: number;
  onPenWidthChange: (pt: number) => void;
  highlighterWidthPt: number;
  onHighlighterWidthChange: (pt: number) => void;
  canUndo: boolean;
  canRedo: boolean;
  onUndo: () => void;
  onRedo: () => void;
  onClose: () => void;
}

export function AnnotToolbar({
  dock,
  onDockChange,
  tool,
  onToolChange,
  highlightColor,
  onHighlightColorChange,
  penColor,
  onPenColorChange,
  penWidthPt,
  onPenWidthChange,
  highlighterWidthPt,
  onHighlighterWidthChange,
  canUndo,
  canRedo,
  onUndo,
  onRedo,
  onClose,
}: ToolbarProps) {
  const pillRef = useRef<HTMLDivElement>(null);
  const sessionRef = useRef<DragSession | null>(null);
  const [drag, setDrag] = useState<DragView | null>(null);

  const visualDock = drag?.originDock ?? dock;
  const vertical = visualDock === "left" || visualDock === "right";
  const palette = tool === "pen" ? PEN_COLORS : HIGHLIGHT_COLORS;
  const activeColor = tool === "pen" ? penColor : highlightColor;
  const activeHex =
    tool === "pen"
      ? colorToHex(penColor)
      : tool === "highlighter"
        ? colorToHex(highlightColor)
        : undefined;
  const widths = tool === "highlighter" ? HIGHLIGHTER_WIDTHS : PEN_WIDTHS;
  const activeWidth = tool === "highlighter" ? highlighterWidthPt : penWidthPt;

  const endDrag = (commit: boolean) => {
    const s = sessionRef.current;
    if (!s) return;
    sessionRef.current = null;
    try {
      if (pillRef.current?.hasPointerCapture(s.pointerId)) {
        pillRef.current.releasePointerCapture(s.pointerId);
      }
    } catch {
      // Ignore if pointer capture already ended.
    }
    if (!s.started) return;
    if (commit) {
      const now = performance.now();
      const stale = now - s.lastTime > 120;
      const vx = stale ? 0 : s.velocity[0];
      const vy = stale ? 0 : s.velocity[1];
      const projected: [number, number] = [
        s.currentAnchor[0] - s.railW + vx * FLICK_PROJECTION_SECS,
        s.currentAnchor[1] + vy * FLICK_PROJECTION_SECS,
      ];
      const finalDock = nearestDockEdge(projected, s.stageW, s.stageH, s.snapTarget);
      onDockChange(finalDock);
    }
    setDrag(null);
  };

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape" && sessionRef.current?.started) {
        e.preventDefault();
        e.stopPropagation();
        endDrag(false);
      }
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  /**
   * Pointer capture is ALWAYS held by the persistent outer `.annot-toolbar` div
   * (never by the grip button or strip content), so collapsing into the 42×42 orb
   * NEVER unmounts the capturing element or cancels the drag.
   */
  function onPillPointerDown(e: ReactPointerEvent<HTMLDivElement>) {
    if (e.button !== 0 || !e.isPrimary) return;
    const target = e.target as HTMLElement;
    const onGrip = Boolean(target.closest(".annot-grip"));
    // Allow dragging from the grip handle or empty pill padding, not tool buttons.
    if (!onGrip && target.closest("button")) return;

    const pill = pillRef.current;
    const host = pill?.parentElement;
    if (!pill || !host) return;

    const hostRect = host.getBoundingClientRect();
    const pillRect = pill.getBoundingClientRect();
    // Account for the open thumbnail rail on desktop widths so left-dock & edge bands match the PDF stage.
    const railEl = host.classList.contains("has-thumbs") && hostRect.width > 600
      ? host.querySelector<HTMLElement>(".reader-rail")
      : null;
    const railW = railEl ? railEl.getBoundingClientRect().width : 0;
    const startCenter: [number, number] = [
      pillRect.left - hostRect.left + pillRect.width * 0.5,
      pillRect.top - hostRect.top + pillRect.height * 0.5,
    ];
    const pointerLocal: [number, number] = [
      e.clientX - hostRect.left,
      e.clientY - hostRect.top,
    ];
    const grabOffset: [number, number] = [
      pointerLocal[0] - startCenter[0],
      pointerLocal[1] - startCenter[1],
    ];
    const stripSize: [number, number] = [pillRect.width, pillRect.height];

    e.preventDefault();
    pill.setPointerCapture(e.pointerId);

    sessionRef.current = {
      pointerId: e.pointerId,
      originDock: dock,
      startClientX: e.clientX,
      startClientY: e.clientY,
      startCenter,
      grabOffset,
      hostLeft: hostRect.left,
      hostTop: hostRect.top,
      railW,
      stageW: Math.max(1, hostRect.width - railW),
      stageH: hostRect.height,
      stripSize,
      currentAnchor: pointerLocal,
      velocity: [0, 0],
      lastTime: performance.now(),
      started: false,
      collapsed: false,
      snapTarget: dock,
    };
  }

  function onPillPointerMove(e: ReactPointerEvent<HTMLDivElement>) {
    const s = sessionRef.current;
    if (!s || e.pointerId !== s.pointerId) return;

    const dx = e.clientX - s.startClientX;
    const dy = e.clientY - s.startClientY;
    const dist = Math.hypot(dx, dy);
    const now = performance.now();

    if (!s.started) {
      if (dist < BAR_DRAG_THRESHOLD) return;
      s.started = true;
      s.lastTime = now;
    }
    if (!s.collapsed && dist >= BAR_COLLAPSE_THRESHOLD) {
      s.collapsed = true;
    }

    const halfOrb = BAR_THICKNESS * 0.5;
    const margin = halfOrb + 8;
    const anchorX = Math.max(margin, Math.min(Math.max(margin, s.railW + s.stageW - margin), s.startCenter[0] + s.grabOffset[0] + dx));
    const anchorY = Math.max(margin, Math.min(Math.max(margin, s.stageH - margin), s.startCenter[1] + s.grabOffset[1] + dy));

    const dt = (now - s.lastTime) / 1000;
    if (dt > 0.002 && dt < 0.2) {
      const instVx = (anchorX - s.currentAnchor[0]) / dt;
      const instVy = (anchorY - s.currentAnchor[1]) / dt;
      s.velocity = [
        s.velocity[0] * 0.45 + instVx * 0.55,
        s.velocity[1] * 0.45 + instVy * 0.55,
      ];
    } else if (dt >= 0.2) {
      s.velocity = [0, 0];
    }
    s.lastTime = now;
    s.currentAnchor = [anchorX, anchorY];
    s.snapTarget = nearestDockEdge([anchorX - s.railW, anchorY], s.stageW, s.stageH, s.snapTarget);

    const width = s.collapsed ? BAR_THICKNESS : s.stripSize[0];
    const height = s.collapsed ? BAR_THICKNESS : s.stripSize[1];
    const offsetX = s.collapsed ? -halfOrb : -s.grabOffset[0] - s.stripSize[0] * 0.5;
    const offsetY = s.collapsed ? -halfOrb : -s.grabOffset[1] - s.stripSize[1] * 0.5;

    setDrag({
      anchorX,
      anchorY,
      width,
      height,
      offsetX,
      offsetY,
      collapsed: s.collapsed,
      snapTarget: s.snapTarget,
      originDock: s.originDock,
      stripSize: s.stripSize,
    });
  }

  function onPillPointerUp(e: ReactPointerEvent<HTMLDivElement>) {
    const s = sessionRef.current;
    if (!s || e.pointerId !== s.pointerId) return;
    endDrag(true);
  }

  function onPillPointerCancel(e: ReactPointerEvent<HTMLDivElement>) {
    const s = sessionRef.current;
    if (!s || e.pointerId !== s.pointerId) return;
    endDrag(false);
  }

  const ActiveToolIcon =
    tool === "pen"
      ? PenLine
      : tool === "highlighter"
        ? Highlighter
        : tool === "eraser"
          ? Eraser
          : MousePointer2;

  const dragStyle = drag
    ? {
        left: `${drag.anchorX + drag.offsetX}px`,
        top: `${drag.anchorY + drag.offsetY}px`,
        right: "auto",
        bottom: "auto",
        width: `${drag.width}px`,
        height: `${drag.height}px`,
        transform: drag.collapsed ? "scale(1.06)" : "scale(1.02)",
        ...(activeHex && drag.collapsed ? { borderColor: activeHex } : {}),
      }
    : undefined;

  // Match drop-zone capsule orientation to target dock edge.
  const dropVertical = drag ? drag.snapTarget === "left" || drag.snapTarget === "right" : false;
  const dropLen = drag
    ? drag.originDock === "left" || drag.originDock === "right"
      ? drag.stripSize[1]
      : drag.stripSize[0]
    : 320;
  const dropStyle = drag
    ? dropVertical
      ? { width: `${BAR_THICKNESS}px`, height: `${Math.max(180, dropLen)}px` }
      : { width: `${Math.max(220, dropLen)}px`, height: `${BAR_THICKNESS}px` }
    : undefined;

  return (
    <>
      {drag && (
        <div
          className={`annot-drop-zone dock-${drag.snapTarget} ${drag.collapsed ? "is-collapsed" : ""}`}
          style={dropStyle}
          aria-hidden="true"
        />
      )}
      <div
        ref={pillRef}
        className={`annot-toolbar dock-${visualDock} ${vertical ? "is-vertical" : ""} ${drag ? "is-dragging" : ""} ${drag?.collapsed ? "is-collapsed" : ""}`}
        role="toolbar"
        aria-label="Annotation tools"
        style={dragStyle}
        onPointerDown={onPillPointerDown}
        onPointerMove={onPillPointerMove}
        onPointerUp={onPillPointerUp}
        onPointerCancel={onPillPointerCancel}
        onLostPointerCapture={onPillPointerCancel}
      >
        {/* Keep both the orb and strip mounted so pointer capture never drops during collapse */}
        <div className={`annot-orb ${drag?.collapsed ? "is-visible" : ""}`} aria-hidden={!drag?.collapsed}>
          <ActiveToolIcon size={18} />
          {activeHex && <span className="annot-orb-dot" style={{ background: activeHex }} />}
        </div>

        <div className={`annot-strip ${drag?.collapsed ? "is-hidden" : ""}`}>
          <button
            type="button"
            className="annot-grip"
            aria-label="Drag to dock annotation bar"
            title="Drag to dock (top, bottom, left, right)"
            tabIndex={drag?.collapsed ? -1 : 0}
          >
            <GripHorizontal size={14} />
          </button>
          <span className="annot-divider" aria-hidden="true" />
          <div className="annot-group">
            <button
              type="button"
              className="annot-btn"
              aria-label="Select & highlight text"
              title="Select & highlight text (V)"
              aria-pressed={tool === "select"}
              onClick={() => onToolChange("select")}
            >
              <MousePointer2 size={15} />
            </button>
            <button
              type="button"
              className="annot-btn"
              aria-label="Pen"
              title="Pen — hold at end to snap shape (P)"
              aria-pressed={tool === "pen"}
              onClick={() => onToolChange("pen")}
            >
              <PenLine size={15} />
            </button>
            <button
              type="button"
              className="annot-btn"
              aria-label="Highlighter"
              title="Highlighter — hold to snap to text/line (H)"
              aria-pressed={tool === "highlighter"}
              onClick={() => onToolChange("highlighter")}
            >
              <Highlighter size={15} />
            </button>
            <button
              type="button"
              className="annot-btn"
              aria-label="Eraser"
              title="Erase stroke or highlight (E)"
              aria-pressed={tool === "eraser"}
              onClick={() => onToolChange("eraser")}
            >
              <Eraser size={15} />
            </button>
          </div>
          {tool !== "eraser" && (
            <>
              <span className="annot-divider" aria-hidden="true" />
              <div className="annot-group annot-swatches" role="group" aria-label="Colors">
                {palette.map((c) => {
                  const active = colorsEqual(c.rgb, activeColor);
                  return (
                    <button
                      key={c.name}
                      type="button"
                      className="annot-swatch"
                      aria-label={c.name}
                      title={c.name}
                      aria-pressed={active}
                      onClick={() => (tool === "pen" ? onPenColorChange(c.rgb) : onHighlightColorChange(c.rgb))}
                    >
                      <span style={{ background: c.hex }} />
                    </button>
                  );
                })}
              </div>
            </>
          )}
          {(tool === "pen" || tool === "highlighter") && (
            <>
              <span className="annot-divider" aria-hidden="true" />
              <div className="annot-group annot-widths" role="group" aria-label="Stroke width">
                {widths.map((w) => {
                  const active = Math.abs(activeWidth - w.pt) < 0.1;
                  return (
                    <button
                      key={w.name}
                      type="button"
                      className="annot-width"
                      aria-label={`${w.name} width`}
                      title={`${w.name} (${w.pt}pt)`}
                      aria-pressed={active}
                      onClick={() => (tool === "highlighter" ? onHighlighterWidthChange(w.pt) : onPenWidthChange(w.pt))}
                    >
                      <span style={{ width: w.dot, height: w.dot }} />
                    </button>
                  );
                })}
              </div>
            </>
          )}
          <span className="annot-divider" aria-hidden="true" />
          <div className="annot-group">
            <button
              type="button"
              className="annot-btn"
              aria-label="Undo"
              title="Undo (Ctrl+Z)"
              disabled={!canUndo}
              onClick={onUndo}
            >
              <Undo2 size={15} />
            </button>
            <button
              type="button"
              className="annot-btn"
              aria-label="Redo"
              title="Redo (Ctrl+Shift+Z)"
              disabled={!canRedo}
              onClick={onRedo}
            >
              <Redo2 size={15} />
            </button>
          </div>
          <span className="annot-divider" aria-hidden="true" />
          <button
            type="button"
            className="annot-btn annot-close"
            aria-label="Close annotation toolbar"
            title="Close annotation toolbar (A)"
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>
      </div>
    </>
  );
}

export function SelectionPicker({
  highlightColor,
  onMarkup,
  onDismiss,
}: {
  highlightColor: readonly [number, number, number];
  onMarkup: (kind: MarkupKind, color: readonly [number, number, number]) => void;
  onDismiss: () => void;
}) {
  return (
    <div className="annot-floating-bar" role="toolbar" aria-label="Highlight selection">
      {HIGHLIGHT_COLORS.map((c) => (
        <button
          key={c.name}
          type="button"
          className="annot-swatch"
          aria-label={`Highlight ${c.name}`}
          title={`Highlight ${c.name}`}
          aria-pressed={colorsEqual(c.rgb, highlightColor)}
          onClick={() => onMarkup("Highlight", c.rgb)}
        >
          <span style={{ background: c.hex }} />
        </button>
      ))}
      <span className="annot-divider" aria-hidden="true" />
      <button
        type="button"
        className="annot-btn"
        aria-label="Underline selection"
        title="Underline (U)"
        onClick={() => onMarkup("Underline", PEN_COLORS[2].rgb)}
      >
        <Underline size={15} />
      </button>
      <button
        type="button"
        className="annot-btn"
        aria-label="Strikethrough selection"
        title="Strikethrough (X)"
        onClick={() => onMarkup("StrikeOut", PEN_COLORS[2].rgb)}
      >
        <Strikethrough size={15} />
      </button>
      <button
        type="button"
        className="annot-btn annot-close"
        aria-label="Dismiss selection bar"
        title="Dismiss (Esc)"
        onClick={onDismiss}
      >
        <X size={14} />
      </button>
    </div>
  );
}

export function SelectedAnnotBar({
  annot,
  onRecolor,
  onChangeKind,
  onDelete,
  onClose,
}: {
  annot: Annotation;
  onRecolor: (color: readonly [number, number, number]) => void;
  onChangeKind: (kind: MarkupKind) => void;
  onDelete: () => void;
  onClose: () => void;
}) {
  const isPenLike =
    (annot.kind.type === "ink" && !annot.kind.highlighter) ||
    (annot.kind.type === "markup" && (annot.kind.kind === "Underline" || annot.kind.kind === "StrikeOut"));
  const palette = isPenLike ? PEN_COLORS : HIGHLIGHT_COLORS;
  const markupKind = annot.kind.type === "markup" ? annot.kind.kind : undefined;

  return (
    <div className="annot-floating-bar" role="toolbar" aria-label="Edit selected annotation">
      {palette.map((c) => (
        <button
          key={c.name}
          type="button"
          className="annot-swatch"
          aria-label={`Change color to ${c.name}`}
          title={`Change color to ${c.name}`}
          aria-pressed={colorsEqual(c.rgb, annot.color)}
          onClick={() => onRecolor(c.rgb)}
        >
          <span style={{ background: c.hex }} />
        </button>
      ))}
      {markupKind && (
        <>
          <span className="annot-divider" aria-hidden="true" />
          <button
            type="button"
            className="annot-btn"
            aria-label="Highlight"
            title="Highlight"
            aria-pressed={markupKind === "Highlight"}
            onClick={() => onChangeKind("Highlight")}
          >
            <Highlighter size={15} />
          </button>
          <button
            type="button"
            className="annot-btn"
            aria-label="Underline"
            title="Underline"
            aria-pressed={markupKind === "Underline"}
            onClick={() => onChangeKind("Underline")}
          >
            <Underline size={15} />
          </button>
          <button
            type="button"
            className="annot-btn"
            aria-label="Strikethrough"
            title="Strikethrough"
            aria-pressed={markupKind === "StrikeOut"}
            onClick={() => onChangeKind("StrikeOut")}
          >
            <Strikethrough size={15} />
          </button>
        </>
      )}
      <span className="annot-divider" aria-hidden="true" />
      <button
        type="button"
        className="annot-btn"
        aria-label="Delete annotation"
        title="Delete annotation (Delete)"
        onClick={onDelete}
      >
        <Trash2 size={15} />
      </button>
      <button
        type="button"
        className="annot-btn annot-close"
        aria-label="Deselect annotation"
        title="Deselect (Esc)"
        onClick={onClose}
      >
        <X size={14} />
      </button>
    </div>
  );
}
