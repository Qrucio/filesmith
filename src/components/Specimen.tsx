import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ScanSearch, SplitSquareHorizontal } from "lucide-react";
import type { Doc } from "../lib/types";
import { megapixels } from "../lib/format";
import { Dot } from "./Bits";

interface Props {
  doc: Doc | null;
  loupe: boolean;
  onToggleLoupe: () => void;
  diff: boolean;
}

const LOUPE = 172;

export function Specimen({ doc, loupe, onToggleLoupe, diff }: Props) {
  const [split, setSplit] = useState(50);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const boxRef = useRef<HTMLDivElement>(null);
  const loupeRef = useRef<HTMLCanvasElement>(null);
  const [outBitmap, setOutBitmap] = useState<ImageBitmap | null>(null);
  const diffRef = useRef<HTMLCanvasElement>(null);
  const [pointer, setPointer] = useState<{ x: number; y: number } | null>(null);

  const outUrl = doc?.measure?.url;

  useLayoutEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const read = () => setBox({ w: el.clientWidth, h: el.clientHeight });
    read();
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, [doc?.id]);

  useEffect(() => {
    let dead = false;
    setOutBitmap(null);
    if (!outUrl) return;
    (async () => {
      try {
        const blob = await (await fetch(outUrl)).blob();
        const bmp = await createImageBitmap(blob);
        if (!dead) setOutBitmap(bmp);
      } catch {
        if (!dead) setOutBitmap(null);
      }
    })();
    return () => {
      dead = true;
    };
  }, [outUrl]);

  /* difference matte, amplified, drawn small and scaled up */
  useEffect(() => {
    const canvas = diffRef.current;
    const src = doc?.bitmap;
    if (!canvas || !src || !outBitmap || !diff) return;
    const w = 420;
    const h = Math.max(1, Math.round((src.height / src.width) * w));
    canvas.width = w;
    canvas.height = h;
    const a = document.createElement("canvas");
    a.width = w;
    a.height = h;
    const actx = ctxOf(a);
    actx.drawImage(src, 0, 0, w, h);
    const b = document.createElement("canvas");
    b.width = w;
    b.height = h;
    const bctx = ctxOf(b);
    bctx.drawImage(outBitmap, 0, 0, w, h);
    const da = actx.getImageData(0, 0, w, h);
    const db = bctx.getImageData(0, 0, w, h);
    const out = ctxOf(canvas).createImageData(w, h);
    for (let i = 0; i < da.data.length; i += 4) {
      const d0 = Math.abs(da.data[i] - db.data[i]);
      const d1 = Math.abs(da.data[i + 1] - db.data[i + 1]);
      const d2 = Math.abs(da.data[i + 2] - db.data[i + 2]);
      const v = Math.min(255, (d0 + d1 + d2) * 3.2);
      const lum = 0.2126 * da.data[i] + 0.7152 * da.data[i + 1] + 0.0722 * da.data[i + 2];
      out.data[i] = Math.max(v, lum * 0.3);
      out.data[i + 1] = lum * 0.26;
      out.data[i + 2] = lum * 0.26;
      out.data[i + 3] = 255;
    }
    ctxOf(canvas).putImageData(out, 0, 0);
  }, [diff, doc?.bitmap, outBitmap]);

  useEffect(() => {
    const canvas = loupeRef.current;
    const src = doc?.bitmap;
    if (!canvas || !src || !loupe) return;
    canvas.width = LOUPE;
    canvas.height = LOUPE;
    const ctx = ctxOf(canvas);
    const activePointer = pointer || (box.w ? { x: box.w / 2, y: box.h / 2 } : null);
    if (!activePointer || !box.w) {
      ctx.clearRect(0, 0, LOUPE, LOUPE);
      return;
    }
    const r = contain(box.w, box.h, src.width, src.height);
    const scale = r.w / src.width;
    const relX = Math.max(0, Math.min(r.w, activePointer.x - r.x));
    const relY = Math.max(0, Math.min(r.h, activePointer.y - r.y));
    const nx = Math.round(relX / scale);
    const ny = Math.round(relY / scale);
    const half = LOUPE / 2;

    ctx.fillStyle = "#121110";
    ctx.fillRect(0, 0, LOUPE, LOUPE);

    // Left half: source
    ctx.save();
    ctx.beginPath();
    ctx.rect(0, 0, half, LOUPE);
    ctx.clip();
    ctx.drawImage(src, half - nx, half - ny);
    ctx.restore();

    // Right half: output (or source if output not ready)
    if (outBitmap) {
      const scaleX = outBitmap.width / src.width;
      const scaleY = outBitmap.height / src.height;
      ctx.save();
      ctx.beginPath();
      ctx.rect(half, 0, half, LOUPE);
      ctx.clip();
      ctx.scale(1 / scaleX, 1 / scaleY);
      ctx.drawImage(outBitmap, (half - nx) * scaleX, (half - ny) * scaleY);
      ctx.restore();
    } else {
      ctx.save();
      ctx.beginPath();
      ctx.rect(half, 0, half, LOUPE);
      ctx.clip();
      ctx.drawImage(src, half - nx, half - ny);
      ctx.restore();
    }

    // High-contrast dividing line
    ctx.strokeStyle = "rgba(255, 255, 255, 0.7)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(half + 0.5, 0);
    ctx.lineTo(half + 0.5, LOUPE);
    ctx.stroke();
  }, [loupe, pointer, doc?.bitmap, outBitmap, box]);

  const onMove = (e: React.PointerEvent) => {
    const el = boxRef.current?.getBoundingClientRect();
    if (!el) return;
    setPointer({ x: e.clientX - el.left, y: e.clientY - el.top });
  };

  const handleToggleLoupe = () => {
    if (!loupe && !pointer && box.w) {
      setPointer({ x: box.w / 2, y: box.h / 2 });
    }
    onToggleLoupe();
  };

  if (!doc) {
    return (
      <div className="relative flex flex-1 items-center justify-center bg-bench">
        <div className="cropmarks absolute inset-6">
          <span className="cm-b" />
        </div>
      </div>
    );
  }

  const measurable = doc.kind === "image" && doc.measure?.state === "measured" && !!outUrl;
  const rect = box.w > 0 && doc.kind === "image" ? contain(box.w, box.h, doc.width, doc.height) : null;

  return (
    <div
      className="relative flex flex-1 select-none items-center justify-center overflow-hidden bg-bench"
      onPointerMove={onMove}
      onPointerLeave={() => setPointer(null)}
    >
      <div className="cropmarks absolute inset-5">
        <span className="cm-b" />
      </div>

      {/* heads-up measurements with crisp typography */}
      <div className="pointer-events-none absolute left-8 top-5 z-10 flex items-center gap-3">
        <span className="num text-[13px] font-medium text-ink-2">
          {doc.width} × {doc.height}
        </span>
        <span className="h-3 w-px bg-line-strong" />
        <span className="num text-[13px] font-medium text-ink-2">
          {doc.kind === "pdf" ? `${doc.pages} pages` : megapixels(doc.width, doc.height)}
        </span>
      </div>

      <div className="absolute right-6 top-4 z-10 flex items-center gap-1.5">
        {diff && measurable && (
          <span className="num flex h-8 items-center gap-2 rounded-[6px] border border-line-strong bg-raise px-3 text-[12px] font-medium text-ink">
            <Dot tone="bad" />
            amplified diff
          </span>
        )}
        {doc.kind === "image" && !diff && (
          <button
            onClick={handleToggleLoupe}
            title="Loupe (L)"
            className={`flex h-8 items-center gap-2 rounded-[6px] border px-3 text-[12px] font-medium transition-all duration-150 cursor-pointer ${
              loupe
                ? "border-accent bg-raise text-ink shadow-sm ring-1 ring-accent/30"
                : "border-line-strong bg-raise/50 text-ink-2 hover:border-ink-2/60 hover:bg-raise hover:text-ink"
            }`}
          >
            <ScanSearch size={14} strokeWidth={1.75} />
            Loupe
          </button>
        )}
      </div>

      <div ref={boxRef} className="relative h-full w-full">
        {doc.kind === "pdf" && doc.thumb ? (
          <div className="flex h-full w-full items-center justify-center p-16">
            <img
              src={doc.thumb}
              alt=""
              className="h-full w-full object-contain shadow-[0_18px_60px_rgba(0,0,0,0.55)]"
              draggable={false}
            />
          </div>
        ) : diff && measurable ? (
          rect && (
            <div
              className="absolute overflow-hidden bg-bench"
              style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h }}
            >
              <canvas ref={diffRef} className="h-full w-full" />
            </div>
          )
        ) : (
          rect && (
            <div
              className="absolute overflow-hidden bg-bench"
              style={{ left: rect.x, top: rect.y, width: rect.w, height: rect.h }}
            >
              <img
                src={doc.url}
                alt=""
                draggable={false}
                className="absolute inset-0 h-full w-full object-cover"
              />
              {measurable && (
                <img
                  src={outUrl}
                  alt=""
                  draggable={false}
                  className="absolute inset-0 h-full w-full object-cover"
                  style={{ clipPath: `inset(0 0 0 ${split}%)` }}
                />
              )}
              {measurable && (
                <div
                  className="absolute inset-y-0 z-10 w-px cursor-ew-resize bg-white/60"
                  style={{ left: `${split}%` }}
                  onPointerDown={(e) => {
                    (e.target as HTMLElement).setPointerCapture(e.pointerId);
                    const move = (ev: PointerEvent) => {
                      const el = boxRef.current?.getBoundingClientRect();
                      const r = boxRef.current && rect;
                      if (!el || !r) return;
                      const p = ((ev.clientX - el.left - r.x) / r.w) * 100;
                      setSplit(Math.min(99, Math.max(1, p)));
                    };
                    const up = () => {
                      window.removeEventListener("pointermove", move);
                      window.removeEventListener("pointerup", up);
                    };
                    window.addEventListener("pointermove", move);
                    window.addEventListener("pointerup", up);
                  }}
                >
                  <div className="absolute left-1/2 top-1/2 flex size-7 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-white/30 bg-paper/90 shadow-md backdrop-blur-[2px]">
                    <SplitSquareHorizontal size={14} strokeWidth={1.75} className="text-ink" />
                  </div>
                </div>
              )}
            </div>
          )
        )}
      </div>

      {loupe && !diff && doc.kind === "image" && (pointer || box.w > 0) && (
        <div
          className="pointer-events-none absolute z-20 overflow-hidden rounded-full border border-line-strong shadow-[0_12px_44px_rgba(0,0,0,0.65)] ring-1 ring-white/10"
          style={{
            left: Math.min((pointer?.x ?? box.w / 2) + 18, Math.max(0, box.w - LOUPE - 12)),
            top: Math.min((pointer?.y ?? box.h / 2) + 18, Math.max(0, box.h - LOUPE - 12)),
            width: LOUPE,
            height: LOUPE,
          }}
        >
          <canvas ref={loupeRef} width={LOUPE} height={LOUPE} />
          <div className="absolute inset-x-0 bottom-2.5 flex justify-between px-3.5">
            <span className="rounded-[3px] bg-black/75 px-1.5 py-0.5 text-[9px] font-mono font-medium tracking-wider text-ink-2 backdrop-blur-[2px]">
              SRC
            </span>
            <span className="rounded-[3px] bg-black/75 px-1.5 py-0.5 text-[9px] font-mono font-medium tracking-wider text-accent backdrop-blur-[2px]">
              OUT
            </span>
          </div>
        </div>
      )}

      {doc.measure?.state === "estimating" && (
        <div className="absolute bottom-5 right-8 z-10 flex items-center gap-2">
          <Dot tone="idle" pulse />
          <span className="num text-[10px] text-ink-3">measuring</span>
        </div>
      )}
    </div>
  );
}

function ctxOf(c: HTMLCanvasElement) {
  return c.getContext("2d", { willReadFrequently: true })!;
}

function contain(bw: number, bh: number, iw: number, ih: number) {
  const padX = 56;
  const padTop = 52;
  const padBottom = 40;
  const w = Math.max(1, bw - padX * 2);
  const h = Math.max(1, bh - padTop - padBottom);
  const s = Math.min(w / iw, h / ih);
  const width = iw * s;
  const height = ih * s;
  return {
    x: (bw - width) / 2,
    y: padTop + (h - height) / 2,
    w: width,
    h: height,
  };
}
