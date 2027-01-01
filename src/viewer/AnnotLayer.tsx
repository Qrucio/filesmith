import { useCallback, useEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";
import {
  HIGHLIGHTER_HOLD_MS,
  HOLD_STILL_RADIUS_PT,
  PEN_HOLD_MS,
  SNAP_MORPH_MS,
  SNAP_PULSE_MS,
  easeOutCubic,
  morphedShapeStrokes,
  recognizeHighlighterLine,
  recognizeShape,
  reshapeShape,
  shapePulseCenter,
  shapeToStrokes,
  snapHighlighterToText,
  type RecognizedShape,
} from "./annot/shape";
import { traceStrokePath } from "./annot/pdfIo";
import {
  ERASER_TOL_PT,
  HIGHLIGHT_INK_OPACITY,
  HIGHLIGHT_OPACITY,
  RDP_EPSILON_NORM,
  SAMPLE_MIN_DIST_NORM,
  SELECT_TOL_PT,
  colorToHex,
  colorToRgba,
  displayToNorm,
  isHighlighterLayer,
  normToDisplay,
  pickAnnotation,
  pickAnnotationsAlongSegment,
  rectToDisplay,
  simplifyRdp,
  type AnnotTool,
  type Annotation,
  type NormPoint,
  type PdfRect,
} from "./annot/types";

interface Props {
  pageNumber: number;
  width: number;
  height: number;
  uprightPagePt: readonly [number, number];
  rotation: number; // 0 | 1 | 2 | 3 (CW 90° steps)
  tool: AnnotTool;
  annotations: readonly Annotation[];
  baseModified: boolean;
  selectedId?: number;
  highlightColor: readonly [number, number, number];
  penColor: readonly [number, number, number];
  penWidthPt: number;
  highlighterWidthPt: number;
  textRects?: readonly PdfRect[];
  version: number;
  onAddInk: (highlighter: boolean, color: readonly [number, number, number], opacity: number, widthPt: number, strokes: NormPoint[][]) => void;
  onAddHighlightRects: (color: readonly [number, number, number], rects: PdfRect[]) => void;
  onEraseIds: (ids: number[]) => void;
  onSelect: (id: number | undefined) => void;
}

type SnappedState =
  | { kind: "shape"; shape: RecognizedShape; fromPoints: NormPoint[]; snapAt: number }
  | { kind: "text"; rects: PdfRect[]; fromPoints: NormPoint[]; snapAt: number };

interface LiveStrokeState {
  pointerId: number;
  highlighter: boolean;
  color: readonly [number, number, number];
  opacity: number;
  widthPt: number;
  points: NormPoint[];
  holdAnchor: NormPoint;
  holdTimer: number | undefined;
  attempted: boolean;
  snapped: SnappedState | undefined;
  animRaf: number;
}

export function AnnotLayer({
  pageNumber,
  width,
  height,
  uprightPagePt,
  rotation,
  tool,
  annotations,
  baseModified,
  selectedId,
  highlightColor,
  penColor,
  penWidthPt,
  highlighterWidthPt,
  textRects,
  version,
  onAddInk,
  onAddHighlightRects,
  onEraseIds,
  onSelect,
}: Props) {
  const liveCanvasRef = useRef<HTMLCanvasElement>(null);
  const liveRef = useRef<LiveStrokeState | null>(null);
  const eraseLastRef = useRef<NormPoint | null>(null);
  const eraseHitSetRef = useRef<Set<number>>(new Set());

  const pointFromEvent = useCallback((e: ReactPointerEvent<HTMLElement>): NormPoint => {
    const rect = e.currentTarget.getBoundingClientRect();
    const dx = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
    const dy = Math.max(0, Math.min(1, (e.clientY - rect.top) / Math.max(1, rect.height)));
    return displayToNorm({ x: dx, y: dy }, rotation);
  }, [rotation]);

  const drawLiveRef = useRef<() => void>(() => {});
  const drawLive = useCallback(() => {
    const canvas = liveCanvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const targetW = Math.max(1, Math.round(width * dpr));
    const targetH = Math.max(1, Math.round(height * dpr));
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const live = liveRef.current;
    if (!live) return;

    const now = performance.now();
    const scale = rotation % 2 === 1 ? width / Math.max(1, uprightPagePt[1]) : width / Math.max(1, uprightPagePt[0]);
    let animating = false;

    if (live.snapped?.kind === "text") {
      const elapsed = now - live.snapped.snapAt;
      const t = easeOutCubic(elapsed / SNAP_MORPH_MS);
      if (elapsed < SNAP_PULSE_MS) animating = true;
      ctx.save();
      ctx.fillStyle = colorToRgba(live.color, HIGHLIGHT_OPACITY * Math.max(0.2, t));
      for (const r of live.snapped.rects) {
        const dr = rectToDisplay(r, rotation);
        ctx.fillRect(dr.x * width, dr.y * height, dr.w * width, dr.h * height);
      }
      ctx.restore();
    } else {
      let strokes: NormPoint[][];
      let pulseCenter: NormPoint | undefined;
      let pulseT = -1;
      if (live.snapped?.kind === "shape") {
        const elapsed = now - live.snapped.snapAt;
        const morphT = easeOutCubic(elapsed / SNAP_MORPH_MS);
        strokes = morphedShapeStrokes(live.snapped.shape, live.snapped.fromPoints, morphT, uprightPagePt);
        if (elapsed < SNAP_PULSE_MS) {
          animating = true;
          pulseCenter = shapePulseCenter(live.snapped.shape);
          pulseT = elapsed / SNAP_PULSE_MS;
        }
      } else {
        strokes = [live.points];
      }

      ctx.save();
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.lineWidth = Math.max(1, live.widthPt * scale);
      ctx.strokeStyle = colorToRgba(live.color, live.opacity);
      for (const s of strokes) {
        traceStrokePath(ctx, s, width, height, rotation, uprightPagePt);
        ctx.stroke();
      }
      if (pulseCenter && pulseT >= 0 && pulseT < 1) {
        const dp = normToDisplay(pulseCenter, rotation);
        ctx.strokeStyle = colorToRgba(live.color, (1 - pulseT) * 0.75);
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(dp.x * width, dp.y * height, 5 + pulseT * 16, 0, Math.PI * 2);
        ctx.stroke();
      }
      ctx.restore();
    }

    if (animating && liveRef.current === live) {
      live.animRaf = requestAnimationFrame(() => drawLiveRef.current());
    }
  }, [width, height, rotation, uprightPagePt]);

  useEffect(() => {
    drawLiveRef.current = drawLive;
  }, [drawLive]);

  const clearHoldTimer = (live: LiveStrokeState | null) => {
    if (!live) return;
    if (live.holdTimer !== undefined) {
      window.clearTimeout(live.holdTimer);
      live.holdTimer = undefined;
    }
    if (live.animRaf) {
      cancelAnimationFrame(live.animRaf);
      live.animRaf = 0;
    }
  };

  const scheduleHoldTimer = useCallback((live: LiveStrokeState) => {
    if (live.holdTimer !== undefined) window.clearTimeout(live.holdTimer);
    const delay = live.highlighter ? HIGHLIGHTER_HOLD_MS : PEN_HOLD_MS;
    live.holdTimer = window.setTimeout(() => {
      live.holdTimer = undefined;
      if (liveRef.current !== live || live.snapped || live.attempted) return;
      live.attempted = true;
      if (live.highlighter) {
        const textHits = textRects ? snapHighlighterToText(live.points, textRects, uprightPagePt) : undefined;
        if (textHits && textHits.length > 0) {
          live.snapped = { kind: "text", rects: textHits, fromPoints: live.points.slice(), snapAt: performance.now() };
          drawLive();
          return;
        }
        const line = recognizeHighlighterLine(live.points, uprightPagePt);
        if (line) {
          live.snapped = { kind: "shape", shape: line, fromPoints: live.points.slice(), snapAt: performance.now() };
          drawLive();
        }
      } else {
        const shape = recognizeShape(live.points, uprightPagePt);
        if (shape) {
          live.snapped = { kind: "shape", shape, fromPoints: live.points.slice(), snapAt: performance.now() };
          drawLive();
        }
      }
    }, delay);
  }, [textRects, uprightPagePt, drawLive]);

  useEffect(() => () => {
    clearHoldTimer(liveRef.current);
    liveRef.current = null;
  }, []);

  // Re-clear live canvas when geometry changes.
  useEffect(() => {
    if (liveRef.current) drawLive();
  }, [drawLive]);

  const finishLive = useCallback((commit: boolean) => {
    const live = liveRef.current;
    if (!live) return;
    clearHoldTimer(live);
    liveRef.current = null;
    const canvas = liveCanvasRef.current;
    if (canvas) canvas.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
    if (!commit) return;

    if (live.snapped?.kind === "text") {
      onAddHighlightRects(live.color, live.snapped.rects);
    } else if (live.snapped?.kind === "shape") {
      const strokes = shapeToStrokes(live.snapped.shape, uprightPagePt);
      if (strokes.length) onAddInk(live.highlighter, live.color, live.opacity, live.widthPt, strokes);
    } else if (live.points.length > 0) {
      const simplified = simplifyRdp(live.points, RDP_EPSILON_NORM);
      onAddInk(live.highlighter, live.color, live.opacity, live.widthPt, [simplified]);
    }
  }, [uprightPagePt, onAddInk, onAddHighlightRects]);

  const handlePointerDown = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !e.isPrimary) return;
    if (tool === "pen" || tool === "highlighter") {
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      const pt = pointFromEvent(e);
      const highlighter = tool === "highlighter";
      const live: LiveStrokeState = {
        pointerId: e.pointerId,
        highlighter,
        color: highlighter ? highlightColor : penColor,
        opacity: highlighter ? HIGHLIGHT_INK_OPACITY : 1,
        widthPt: highlighter ? highlighterWidthPt : penWidthPt,
        points: [pt],
        holdAnchor: pt,
        holdTimer: undefined,
        attempted: false,
        snapped: undefined,
        animRaf: 0,
      };
      liveRef.current = live;
      scheduleHoldTimer(live);
      drawLive();
    } else if (tool === "eraser") {
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      const pt = pointFromEvent(e);
      eraseLastRef.current = pt;
      eraseHitSetRef.current = new Set();
      const idx = pickAnnotation(annotations, pt, ERASER_TOL_PT, uprightPagePt);
      if (idx >= 0) eraseHitSetRef.current.add(annotations[idx].id);
    }
  }, [tool, pointFromEvent, highlightColor, penColor, highlighterWidthPt, penWidthPt, scheduleHoldTimer, drawLive, annotations, uprightPagePt]);

  const handlePointerMove = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    if (!e.isPrimary) return;
    const live = liveRef.current;
    if (live && e.pointerId === live.pointerId) {
      const pt = pointFromEvent(e);
      if (live.snapped?.kind === "shape") {
        live.snapped = { ...live.snapped, shape: reshapeShape(live.snapped.shape, pt, uprightPagePt) };
        drawLive();
        return;
      }
      if (live.snapped?.kind === "text") {
        if (textRects) {
          const nextRects = snapHighlighterToText([live.snapped.fromPoints[0], pt], textRects, uprightPagePt);
          if (nextRects?.length) {
            live.snapped = { ...live.snapped, rects: nextRects };
            drawLive();
          }
        }
        return;
      }
      const last = live.points[live.points.length - 1];
      const dx = pt.x - last.x;
      const dy = pt.y - last.y;
      if (dx * dx + dy * dy >= SAMPLE_MIN_DIST_NORM * SAMPLE_MIN_DIST_NORM) {
        live.points.push(pt);
        drawLive();
      }
      const driftPt = Math.hypot(
        (pt.x - live.holdAnchor.x) * uprightPagePt[0],
        (pt.y - live.holdAnchor.y) * uprightPagePt[1],
      );
      if (driftPt > HOLD_STILL_RADIUS_PT) {
        live.holdAnchor = pt;
        live.attempted = false;
        scheduleHoldTimer(live);
      }
      return;
    }
    if (tool === "eraser" && eraseLastRef.current) {
      const pt = pointFromEvent(e);
      const hits = pickAnnotationsAlongSegment(annotations, eraseLastRef.current, pt, ERASER_TOL_PT, uprightPagePt);
      for (const id of hits) eraseHitSetRef.current.add(id);
      eraseLastRef.current = pt;
    }
  }, [tool, pointFromEvent, uprightPagePt, textRects, drawLive, scheduleHoldTimer, annotations]);

  const handlePointerUp = useCallback((e: ReactPointerEvent<HTMLDivElement>) => {
    if (!e.isPrimary) return;
    if (liveRef.current && e.pointerId === liveRef.current.pointerId) {
      finishLive(true);
      return;
    }
    if (tool === "eraser" && eraseLastRef.current) {
      const ids = Array.from(eraseHitSetRef.current);
      eraseLastRef.current = null;
      eraseHitSetRef.current.clear();
      if (ids.length) onEraseIds(ids);
    }
  }, [tool, finishLive, onEraseIds]);

  const handlePointerCancel = useCallback(() => {
    if (liveRef.current) finishLive(false);
    eraseLastRef.current = null;
    eraseHitSetRef.current.clear();
  }, [finishLive]);

  const handleSelectClick = useCallback((e: React.MouseEvent<SVGSVGElement>) => {
    if (tool !== "select") return;
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    const rect = e.currentTarget.getBoundingClientRect();
    const dx = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
    const dy = Math.max(0, Math.min(1, (e.clientY - rect.top) / Math.max(1, rect.height)));
    const pt = displayToNorm({ x: dx, y: dy }, rotation);
    const idx = pickAnnotation(annotations, pt, SELECT_TOL_PT, uprightPagePt);
    onSelect(idx >= 0 ? annotations[idx].id : undefined);
  }, [tool, rotation, annotations, uprightPagePt, onSelect]);

  // Only render overlay annotations not already painted in PDF.js's base canvas.
  const overlayAnnots = baseModified ? annotations : annotations.filter((a) => !a.inBaseRaster);
  const scale = rotation % 2 === 1 ? width / Math.max(1, uprightPagePt[1]) : width / Math.max(1, uprightPagePt[0]);
  const selectedAnnot = selectedId !== undefined ? annotations.find((a) => a.id === selectedId) : undefined;
  const selectedBox = selectedAnnot ? rectToDisplay(selectedAnnot.bbox, rotation) : undefined;
  const interactive = tool !== "select";

  const svgPathForStroke = (points: readonly NormPoint[]) => {
    if (!points.length) return "";
    const pts = points.map((p) => {
      const dp = normToDisplay(p, rotation);
      return [dp.x * width, dp.y * height] as const;
    });
    if (pts.length === 1) return `M ${pts[0][0]} ${pts[0][1]} L ${pts[0][0] + 0.01} ${pts[0][1]}`;
    const sharp = pts.length === 2 || (() => {
      const n = points.length;
      if (n < 4 || n > 13) return false;
      const f = points[0], l = points[n - 1];
      return (f.x - l.x) * (f.x - l.x) + (f.y - l.y) * (f.y - l.y) <= 1e-6;
    })();
    if (sharp) {
      return `M ${pts.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join(" L ")}`;
    }
    let d = `M ${pts[0][0].toFixed(1)} ${pts[0][1].toFixed(1)}`;
    for (let i = 1; i < pts.length - 1; i++) {
      const mx = (pts[i][0] + pts[i + 1][0]) * 0.5;
      const my = (pts[i][1] + pts[i + 1][1]) * 0.5;
      d += ` Q ${pts[i][0].toFixed(1)} ${pts[i][1].toFixed(1)} ${mx.toFixed(1)} ${my.toFixed(1)}`;
    }
    const last = pts[pts.length - 1];
    d += ` L ${last[0].toFixed(1)} ${last[1].toFixed(1)}`;
    return d;
  };

  const drawTool = tool === "pen" || tool === "highlighter";

  return (
    <>
      {(overlayAnnots.length > 0 || selectedBox) && (
        <svg
          className="annot-svg"
          data-page={pageNumber}
          data-annot-ver={version}
          width={width}
          height={height}
          viewBox={`0 0 ${width} ${height}`}
          aria-hidden="true"
          onClick={handleSelectClick}
        >
          {/* Highlighter layer with multiply blend so underlying PDF text stays sharp */}
          <g className="annot-multiply-group">
            {overlayAnnots.filter(isHighlighterLayer).map((a) => {
              const hex = colorToHex(a.color);
              if (a.kind.type === "markup") {
                return (
                  <g key={a.id} opacity={a.opacity}>
                    {a.kind.rects.map((r, i) => {
                      const dr = rectToDisplay(r, rotation);
                      return (
                        <rect
                          key={i}
                          x={dr.x * width}
                          y={dr.y * height}
                          width={dr.w * width}
                          height={dr.h * height}
                          fill={hex}
                          rx={1.5}
                        />
                      );
                    })}
                  </g>
                );
              }
              return (
                <g key={a.id} opacity={a.opacity}>
                  {a.kind.strokes.map((s, i) => (
                    <path
                      key={i}
                      d={svgPathForStroke(s)}
                      fill="none"
                      stroke={hex}
                      strokeWidth={Math.max(1, a.kind.type === "ink" ? a.kind.widthPt * scale : 12)}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  ))}
                </g>
              );
            })}
          </g>
          {/* Opaque pen ink, underline, and strikethrough layer */}
          {overlayAnnots.filter((a) => !isHighlighterLayer(a)).map((a) => {
            const hex = colorToHex(a.color);
            if (a.kind.type === "markup") {
              const isUl = a.kind.kind === "Underline";
              return (
                <g key={a.id} opacity={a.opacity}>
                  {a.kind.rects.map((r, i) => {
                    const dr = rectToDisplay(r, rotation);
                    const y = isUl ? (dr.y + dr.h) * height - 1.5 : (dr.y + dr.h * 0.52) * height;
                    const lw = Math.max(1.2, Math.min(3.5, Math.min(dr.w * width, dr.h * height) * 0.1));
                    return (
                      <line
                        key={i}
                        x1={dr.x * width}
                        y1={y}
                        x2={(dr.x + dr.w) * width}
                        y2={y}
                        stroke={hex}
                        strokeWidth={lw}
                        strokeLinecap="round"
                      />
                    );
                  })}
                </g>
              );
            }
            return (
              <g key={a.id} opacity={a.opacity}>
                {a.kind.strokes.map((s, i) => (
                  <path
                    key={i}
                    d={svgPathForStroke(s)}
                    fill="none"
                    stroke={hex}
                    strokeWidth={Math.max(1, a.kind.type === "ink" ? a.kind.widthPt * scale : 3)}
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                ))}
              </g>
            );
          })}
          {selectedBox && (
            <rect
              className="annot-selection-box"
              x={selectedBox.x * width - 3}
              y={selectedBox.y * height - 3}
              width={selectedBox.w * width + 6}
              height={selectedBox.h * height + 6}
              rx={3}
              fill="none"
              strokeWidth={1.5}
              strokeDasharray="4 3"
            />
          )}
        </svg>
      )}
      {drawTool && (
        <canvas
          ref={liveCanvasRef}
          className={`annot-live ${tool === "highlighter" ? "annot-multiply" : ""}`}
          style={{ width, height }}
          aria-hidden="true"
        />
      )}
      {interactive && (
        <div
          className={`annot-input tool-${tool}`}
          role="application"
          aria-label={`Annotate page ${pageNumber} with ${tool}`}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={handlePointerCancel}
          onLostPointerCapture={handlePointerCancel}
        />
      )}
    </>
  );
}
