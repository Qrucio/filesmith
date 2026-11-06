import { useEffect, useRef, useState, useMemo } from "react";
import { ArrowRight, Copy, X, RefreshCw, ChevronDown } from "lucide-react";
import type { Doc, Format, Settings } from "../lib/types";
import { formatLabel, splitBytes, deltaPct, parseSize, snapSize, bytes, KB, MB } from "../lib/format";
import { estimateBytes, probes, verdictLabel } from "../lib/image";
import { Dot, Rule, Chip } from "./Bits";
import { CEILINGS } from "../state/useWorkbench";
import { estimatePdfBytes, pdfBytesFromCost } from "../lib/pdf";
import { NumberTicker } from "./ui/number-ticker";

interface Props {
  doc: Doc;
  onChange: (patch: Partial<Settings>) => void;
  onSave: () => void;
  onCopy: () => void;
  onClose: () => void;
  receipt: string | null;
  formatOptions: Format[];
}

const SIZES = [3200, 2400, 1800, 1200, 800];

export function Instrument({ doc, onChange, onSave, onCopy, onClose, receipt, formatOptions }: Props) {
  const [open, setOpen] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [dragBytes, setDragBytes] = useState<number | null>(null);
  const [isEditingSize, setIsEditingSize] = useState(false);
  const [sizeInputText, setSizeInputText] = useState("");
  const [isDropdownOpen, setIsDropdownOpen] = useState(false);

  const initialEditValue = useRef<string>("");
  const sliderRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const dropdownRef = useRef<HTMLDivElement>(null);

  const s = doc.settings;
  const m = doc.measure;
  const before = splitBytes(doc.size);

  const lossless = s.format === "png" || doc.kind === "pdf";
  const quality = Math.round((m?.quality ?? s.quality) * 100);
  const measuring = !m || m.state === "estimating";
  const exempt = m?.state === "exempt";
  const blocked = m?.state === "blocked";
  const tone =
    m?.verdict === "indistinguishable"
      ? "good"
      : m?.verdict === "softened"
        ? "warn"
        : m?.verdict === "artifacted"
          ? "bad"
          : "idle";

  // Target bytes to display:
  // If actively dragging: use snapped dragBytes
  // If ceiling is active and measured size is within 3.5% of ceiling: display s.ceiling directly!
  // If estimating with an active ceiling: display s.ceiling directly
  // Otherwise display measured bytes
  const currentBytes = useMemo(() => {
    if (isDragging && dragBytes != null) return dragBytes;
    if (s.ceiling != null) {
      if (m && !blocked && Math.abs(m.bytes - s.ceiling) / s.ceiling < 0.035) {
        return s.ceiling;
      }
      if (!m || m.state === "estimating") {
        return s.ceiling;
      }
    }
    return m?.bytes ?? doc.size;
  }, [isDragging, dragBytes, s.ceiling, m, blocked, doc.size]);

  const after = splitBytes(currentBytes);
  const delta = deltaPct(doc.size, currentBytes);

  const ratio = m && doc.size > 0 ? Math.min(1, Math.max(0.02, currentBytes / doc.size)) : 1;
  const ceilingRatio = s.ceiling && doc.size > 0 ? Math.min(1, Math.max(0.02, s.ceiling / doc.size)) : null;

  // Number ticker value and precision
  const targetNum = useMemo(() => {
    const val = parseFloat(after.value.replace(/,/g, ""));
    return isNaN(val) ? 0 : val;
  }, [after.value]);

  const decimalPlaces = useMemo(() => {
    return after.value.includes(".") ? after.value.split(".")[1].length : 0;
  }, [after.value]);

  // Is the new size smaller or currently dragging?
  const isTargetGreen = isDragging || delta < 0;

  // Start editing custom size text in-line
  const startEditing = () => {
    initialEditValue.current = after.value;
    setSizeInputText(after.value);
    setIsEditingSize(true);
    setIsDropdownOpen(false);
  };

  useEffect(() => {
    if (isEditingSize) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [isEditingSize]);

  const commitSizeInput = () => {
    setIsEditingSize(false);
    const trimmed = sizeInputText.trim().toLowerCase();
    // Quality of life: If unchanged, do NOT trigger re-measurement!
    if (trimmed === initialEditValue.current.trim().toLowerCase()) {
      return;
    }
    if (trimmed === "auto" || trimmed === "none" || trimmed === "no limit" || trimmed === "clear") {
      if (s.ceiling !== null) {
        onChange({ ceiling: null, pinned: true });
      }
      return;
    }
    let parsed = parseSize(trimmed);
    if (!parsed && !isNaN(Number(trimmed))) {
      const num = Number(trimmed);
      if (num > 0) {
        parsed = Math.round(after.unit === "MB" ? num * MB : num * KB);
      }
    }
    if (parsed && parsed > 0) {
      // If parsed value matches current ceiling, do not re-measure
      if (s.ceiling && Math.abs(parsed - s.ceiling) < 512) {
        return;
      }
      onChange({ ceiling: parsed, pinned: true });
    }
  };

  // Close dropdown on click outside
  useEffect(() => {
    const handleClickOutside = (e: MouseEvent) => {
      if (dropdownRef.current && !dropdownRef.current.contains(e.target as Node)) {
        setIsDropdownOpen(false);
      }
    };
    if (isDropdownOpen) {
      window.addEventListener("mousedown", handleClickOutside);
      return () => window.removeEventListener("mousedown", handleClickOutside);
    }
  }, [isDropdownOpen]);

  // Slider pointer handling: instant 1:1 snapped update without spring lag
  const handleSliderPointerDown = (e: React.PointerEvent) => {
    const slider = sliderRef.current;
    if (!slider) return;
    const rect = slider.getBoundingClientRect();

    let lastTarget = currentBytes;

    const updateFromPosition = (clientX: number) => {
      const rel = Math.max(0.02, Math.min(1, (clientX - rect.left) / rect.width));
      const rawTarget = Math.round(doc.size * rel);
      const target = snapSize(rawTarget, doc.size);
      lastTarget = target;
      setDragBytes(target);
    };

    setIsDragging(true);
    updateFromPosition(e.clientX);

    const onPointerMove = (ev: PointerEvent) => {
      updateFromPosition(ev.clientX);
    };

    const onPointerUp = () => {
      setIsDragging(false);
      setDragBytes(null);
      if (s.ceiling !== lastTarget) {
        onChange({ ceiling: lastTarget, pinned: true });
      }
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
    };

    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp);
  };

  return (
    <aside className="flex w-[400px] shrink-0 flex-col border-l border-line bg-panel overflow-y-auto scroll-thin">
      {/* 1. Header */}
      <div className="flex items-start gap-3 px-6 pb-4 pt-5">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h2 className="truncate text-[15px] font-medium text-ink">{doc.name}</h2>
          </div>
          <p className="num mt-1 text-[13px] font-medium text-ink-2">
            {doc.kind === "pdf"
              ? `PDF · ${doc.pages} pages`
              : `${formatLabel(s.format)} · ${doc.width} × ${doc.height}`}
          </p>
        </div>
        <button
          onClick={onClose}
          className="rounded-[5px] p-1.5 text-ink-2 transition-colors duration-150 hover:bg-raise hover:text-ink cursor-pointer"
          aria-label="Close file"
        >
          <X size={15} strokeWidth={1.75} />
        </button>
      </div>

      <Rule />

      {/* 2. Combined Size Readout, Inline Textbox, Dropdown & Interactive Slider */}
      <div className="px-6 py-4">
        {/* Comparison Readout */}
        <div className="flex items-baseline justify-between">
          <div className="flex items-baseline gap-2.5">
            {/* Before size */}
            <div className="flex items-baseline gap-1 text-ink-2">
              <span className="num text-[17px] font-medium leading-none">{before.value}</span>
              <span className="num text-[11px] font-medium text-ink-3">{before.unit}</span>
            </div>

            <ArrowRight size={15} strokeWidth={2} className="shrink-0 text-ink-3 self-center" />

            {/* Target / New size with seamless in-line editing and dropdown */}
            <div className="relative flex items-baseline gap-1.5">
              {isEditingSize ? (
                <input
                  ref={inputRef}
                  value={sizeInputText}
                  onChange={(e) => setSizeInputText(e.target.value)}
                  onBlur={commitSizeInput}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") commitSizeInput();
                    if (e.key === "Escape") setIsEditingSize(false);
                  }}
                  className="num text-[34px] font-semibold leading-none tracking-[-0.03em] text-good bg-transparent border-b-2 border-accent outline-none p-0 m-0 tabular-nums select-all transition-none"
                  style={{ width: `${Math.max(2, sizeInputText.length)}ch` }}
                  title="Press Enter to apply or Escape to cancel"
                />
              ) : (
                <button
                  type="button"
                  onClick={startEditing}
                  className="flex items-baseline rounded-[3px] transition-colors hover:bg-raise/80 cursor-text text-left"
                  title="Click to type size in-line"
                >
                  <span
                    className={`num text-[34px] font-semibold leading-none tracking-[-0.03em] ${
                      isTargetGreen ? "text-good" : blocked ? "text-bad" : "text-ink"
                    }`}
                  >
                    {measuring && !isDragging ? (
                      "···"
                    ) : (
                      <NumberTicker
                        value={targetNum}
                        decimalPlaces={decimalPlaces}
                        animate={!isDragging}
                        className={isTargetGreen ? "text-good" : blocked ? "text-bad" : "text-ink"}
                      />
                    )}
                  </span>
                </button>
              )}

              <span
                className={`num text-[13px] font-semibold ${
                  isTargetGreen ? "text-good" : "text-ink-2"
                }`}
              >
                {after.unit}
              </span>

                  {/* Dropdown Chevron button */}
                  <div className="relative" ref={dropdownRef}>
                    <button
                      type="button"
                      onClick={() => setIsDropdownOpen((v) => !v)}
                      className={`flex size-6 items-center justify-center rounded-[4px] border transition-all cursor-pointer ${
                        isDropdownOpen
                          ? "border-accent bg-raise text-accent ring-1 ring-accent/30"
                          : "border-line bg-raise/40 text-ink-3 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
                      }`}
                      title="Common size presets menu"
                    >
                      <ChevronDown
                        size={13}
                        strokeWidth={2}
                        className={`transition-transform duration-150 ${isDropdownOpen ? "rotate-180" : ""}`}
                      />
                    </button>

                    {/* Dropdown Menu */}
                    {isDropdownOpen && (
                      <div className="enter absolute left-0 top-8 z-30 w-[240px] rounded-[8px] border border-line-strong bg-raise/95 p-1.5 shadow-[0_16px_48px_rgba(0,0,0,0.65)] backdrop-blur-md">
                        <div className="px-2 py-1 text-[10px] font-mono font-medium text-ink-3 uppercase tracking-wider">
                          Preset Limits
                        </div>
                        {CEILINGS.map((c) => (
                          <button
                            key={c.label}
                            type="button"
                            onClick={() => {
                              onChange({ ceiling: c.bytes, pinned: true });
                              setIsDropdownOpen(false);
                            }}
                            className={`flex w-full items-center justify-between rounded-[5px] px-2.5 py-1.5 text-left transition-colors cursor-pointer ${
                              s.ceiling === c.bytes
                                ? "bg-panel text-ink font-semibold"
                                : "text-ink-2 hover:bg-panel/70 hover:text-ink"
                            }`}
                          >
                            <span className="num text-[13px]">{c.label}</span>
                            <span className="text-[11px] text-ink-3">{c.note}</span>
                          </button>
                        ))}
                        <div className="my-1 h-px bg-line-strong" />
                        <button
                          type="button"
                          onClick={() => {
                            setIsDropdownOpen(false);
                            startEditing();
                          }}
                          className="flex w-full items-center justify-between rounded-[5px] px-2.5 py-1.5 text-left text-ink-2 transition-colors hover:bg-panel/70 hover:text-ink cursor-pointer"
                        >
                          <span className="text-[12px]">Custom limit...</span>
                          <span className="text-[10px] font-mono text-ink-3">type size</span>
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            onChange({ ceiling: null, pinned: true });
                            setIsDropdownOpen(false);
                          }}
                          className={`flex w-full items-center justify-between rounded-[5px] px-2.5 py-1.5 text-left transition-colors cursor-pointer ${
                            !s.ceiling
                              ? "bg-panel text-ink font-semibold"
                              : "text-ink-2 hover:bg-panel/70 hover:text-ink"
                          }`}
                        >
                          <span className="text-[12px]">Auto (No limit)</span>
                          <span className="text-[10px] font-mono text-ink-3">native</span>
                        </button>
                      </div>
                    )}
                  </div>
            </div>
          </div>

          {/* Delta percentage badge */}
          <span
            className={`num rounded-[4px] px-2 py-0.5 text-[12px] font-medium transition-colors duration-150 ${
              blocked
                ? "bg-bad/15 text-bad"
                : delta < 0
                  ? "bg-good/15 text-good"
                  : "bg-raise text-ink-2"
            }`}
          >
            {measuring && !isDragging
              ? "measuring"
              : delta === 0
                ? "original"
                : `${delta > 0 ? "+" : ""}${delta}%`}
          </span>
        </div>

        {/* Tactile Interactive Draggable Slider - Zero lag during drag */}
        <div className="mt-4">
          <div
            ref={sliderRef}
            onPointerDown={handleSliderPointerDown}
            className="group relative flex h-7 items-center cursor-grab active:cursor-grabbing select-none"
            title="Drag slider to set target file size"
          >
            {/* Slider track background */}
            <div className="relative h-2 w-full rounded-full bg-raise border border-line-strong transition-colors group-hover:border-ink-2/40 overflow-hidden">
              {/* Active size fill bar - transition-none while dragging for zero latency */}
              <div
                className={`h-full rounded-full ${
                  isDragging ? "transition-none" : "transition-all duration-150"
                } ${isDragging || delta < 0 ? "bg-good/40" : "bg-accent/40"}`}
                style={{ width: `${Math.min(100, Math.max(0, ratio * 100))}%` }}
              />
            </div>

            {/* Ceiling constraint guideline if active */}
            {ceilingRatio !== null && (
              <div
                className="pointer-events-none absolute top-1 bottom-1 w-0.5 border-l-2 border-dashed border-accent z-10"
                style={{ left: `${ceilingRatio * 100}%` }}
              />
            )}

            {/* Draggable thumb - transition-none while dragging for zero latency */}
            <div
              className={`absolute flex items-center justify-center -translate-x-1/2 ${
                isDragging ? "transition-none scale-110" : "transition-transform duration-150 group-hover:scale-105"
              }`}
              style={{ left: `${ratio * 100}%` }}
            >
              <div
                className={`size-4 rounded-full border-2 border-paper shadow-md transition-colors ${
                  isDragging || delta < 0
                    ? "bg-good ring-2 ring-good/40"
                    : "bg-ink ring-2 ring-white/20"
                }`}
              />
            </div>
          </div>

          {/* High-contrast axis labels */}
          <div className="num mt-1 flex items-center justify-between text-[12px] font-medium text-ink-2">
            <span>0</span>
            {s.ceiling && (
              <span className="text-[11px] font-mono text-accent">
                limit: {bytes(s.ceiling)}
              </span>
            )}
            <span>{bytes(doc.size)}</span>
          </div>
        </div>

        {/* Quick Size Presets & Reset Combined Controls */}
        <div className="mt-3 flex flex-wrap items-center gap-1.5">
          {CEILINGS.map((c) => {
            const isActive = s.ceiling === c.bytes;
            return (
              <button
                key={c.label}
                type="button"
                onClick={() => onChange({ ceiling: c.bytes, pinned: true })}
                className={`num h-6 px-2.5 rounded-[5px] text-[11px] font-medium border transition-all cursor-pointer ${
                  isActive
                    ? "border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold"
                    : "border-line bg-raise/50 text-ink-2 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
                }`}
              >
                {c.label}
              </button>
            );
          })}
          {s.ceiling ? (
            <button
              type="button"
              onClick={() => onChange({ ceiling: null, pinned: true })}
              className="h-6 px-2 rounded-[5px] text-[11px] font-medium border border-line bg-raise/40 text-ink-3 hover:text-ink hover:border-ink-2/50 transition-colors flex items-center gap-1 cursor-pointer"
              title="Remove size limit"
            >
              <RefreshCw size={11} strokeWidth={1.75} />
              auto
            </button>
          ) : (
            <span className="num h-6 px-2.5 rounded-[5px] text-[11px] font-medium border border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold flex items-center">
              auto
            </span>
          )}
        </div>
      </div>

      <Rule />

      {/* 3. File Format & Quality Settings (Moved right below Size!) */}
      <div className="px-6 py-4">
        <div className="flex gap-1.5">
          {doc.kind === "pdf" ? (
            <>
              <Chip
                label="dpi"
                value={String(s.dpi)}
                active={open === "dpi"}
                onClick={() => setOpen(open === "dpi" ? null : "dpi")}
                pinned={s.pinned}
              />
              <Chip label="pages" value={`1–${doc.pages}`} hasMenu={false} />
              <Chip label="colour" value="keep" hasMenu={false} />
            </>
          ) : (
            <>
              <Chip
                label="format"
                value={formatLabel(s.format)}
                active={open === "format"}
                onClick={() => setOpen(open === "format" ? null : "format")}
                pinned={s.pinned}
              />
              <Chip
                label="size"
                value={s.maxEdge ? `${s.maxEdge} px` : "native"}
                active={open === "size"}
                onClick={() => setOpen(open === "size" ? null : "size")}
                pinned={s.pinned}
              />
              <Chip
                label="quality"
                value={lossless ? "max" : `${quality}%`}
                active={open === "quality"}
                onClick={() => setOpen(open === "quality" ? null : "quality")}
                pinned={s.pinned}
              />
              <Chip
                label="meta"
                value={s.stripMeta ? "stripped" : "kept"}
                hasMenu={false}
                onClick={() => onChange({ stripMeta: !s.stripMeta, pinned: true })}
              />
            </>
          )}
        </div>

        {/* Expandable Format Drawer */}
        {open === "format" && (
          <div className="enter mt-2.5 grid grid-cols-4 gap-1.5 rounded-[8px] border border-line-strong bg-raise/80 p-2">
            {formatOptions.map((f) => (
              <button
                key={f}
                type="button"
                onClick={() => {
                  onChange({ format: f, pinned: true });
                  setOpen(null);
                }}
                className={`h-8 rounded-[5px] border text-[12px] font-medium transition-all cursor-pointer ${
                  s.format === f
                    ? "border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold"
                    : "border-line text-ink-2 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
                }`}
              >
                {formatLabel(f)}
              </button>
            ))}
          </div>
        )}

        {/* Expandable Dimensions Drawer */}
        {open === "size" && (
          <div className="enter mt-2.5 grid grid-cols-5 gap-1.5 rounded-[8px] border border-line-strong bg-raise/80 p-2">
            <button
              type="button"
              onClick={() => {
                onChange({ maxEdge: null, pinned: true });
                setOpen(null);
              }}
              className={`h-8 rounded-[5px] border text-[12px] font-medium transition-all cursor-pointer ${
                !s.maxEdge
                  ? "border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold"
                  : "border-line text-ink-2 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
              }`}
            >
              native
            </button>
            {SIZES.map((px) => (
              <button
                key={px}
                type="button"
                onClick={() => {
                  onChange({ maxEdge: px, pinned: true });
                  setOpen(null);
                }}
                className={`h-8 rounded-[5px] border text-[12px] font-medium transition-all cursor-pointer ${
                  s.maxEdge === px
                    ? "border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold"
                    : "border-line text-ink-2 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
                }`}
              >
                {px}
              </button>
            ))}
          </div>
        )}

        {/* Expandable DPI Drawer (PDF) */}
        {open === "dpi" && (
          <div className="enter mt-2.5 grid grid-cols-4 gap-1.5 rounded-[8px] border border-line-strong bg-raise/80 p-2">
            {[72, 150, 300, 600].map((d) => (
              <button
                key={d}
                type="button"
                onClick={() => {
                  onChange({ dpi: d, pinned: true });
                  setOpen(null);
                }}
                className={`h-8 rounded-[5px] border text-[12px] font-medium transition-all cursor-pointer ${
                  s.dpi === d
                    ? "border-accent bg-raise text-ink ring-1 ring-accent/30 font-semibold"
                    : "border-line text-ink-2 hover:border-ink-2/60 hover:text-ink hover:bg-raise"
                }`}
              >
                {d}
              </button>
            ))}
          </div>
        )}

        {/* Expandable Quality Drawer */}
        {open === "quality" && (
          <div className="enter mt-3 rounded-[8px] border border-line-strong bg-raise/70 p-3.5">
            <div className="flex items-center justify-between text-[13px]">
              <span className="font-medium text-ink-2">Quality retention</span>
              <span className="num text-[14px] font-semibold text-ink">{quality}%</span>
            </div>
            <input
              type="range"
              min={5}
              max={97}
              value={quality}
              onChange={(e) =>
                onChange({ quality: Number(e.target.value) / 100, ceiling: null, pinned: true })
              }
              className="mt-3 h-2 w-full cursor-pointer appearance-none rounded-full bg-panel border border-line-strong accent-good"
            />
            <div className="num mt-2 flex justify-between text-[12px] font-medium text-ink-2">
              <span>5% (max compression)</span>
              <span>97% (visually lossless)</span>
            </div>
          </div>
        )}
      </div>

      <Rule />

      {/* 4. Comparison & Differences Section (Comes later on!) */}
      <div>
        {/* Perceptual Quality Status & PSNR dB */}
        <div className="flex items-center justify-between px-6 py-3.5 bg-raise/20">
          <div className="flex items-center gap-2.5">
            <Dot tone={tone} />
            <span className="text-[13px] font-semibold text-ink capitalize">
              {measuring ? "measuring perceptual quality" : verdictLabel(m!.verdict)}
            </span>
          </div>
          <span className="num text-[13px] font-semibold text-ink-2">
            {measuring || exempt
              ? ""
              : doc.kind === "pdf"
                ? `${m!.dpi ?? s.dpi} DPI`
                : `${m!.psnr.toFixed(1)} dB`}
          </span>
        </div>

        {/* Perceptual description */}
        <div className="px-6 pb-3 pt-1">
          <p className="text-[13px] leading-[1.5] text-ink-2">
            {doc.kind === "pdf" ? (
              <>
                <span className="num font-medium text-ink">{m?.dpi ?? s.dpi} DPI</span> across{" "}
                {doc.pages} pages.{" "}
                {(m?.dpi ?? s.dpi) >= 200 ? "Print ready." : "Optimized for screens."}
              </>
            ) : lossless ? (
              <>
                <span className="num font-medium text-ink">Lossless</span>. Exact pixels preserved,
                size determined by structure.
              </>
            ) : (
              <>
                <span className="num font-medium text-ink">{quality}% quality</span> at{" "}
                <span className="num font-medium text-ink">{m?.width ?? doc.width} px</span>.{" "}
                {m?.verdict === "indistinguishable"
                  ? "Zero noticeable degradation."
                  : m?.verdict === "softened"
                    ? "Subtle fine texture softened to maintain target size."
                    : m?.verdict === "artifacted"
                      ? "High compression artifacts visible at this target."
                      : "Calculating..."}
              </>
            )}
          </p>
        </div>

        {/* Visual Probes: Fine Detail vs Smooth Gradient */}
        {!exempt && !blocked && doc.kind === "image" && m?.url && <Probes doc={doc} />}

        {/* Size vs Quality Curve Graph */}
        {doc.kind === "image" && doc.curve && doc.curve.length > 1 && !exempt && (
          <CurveStrip doc={doc} />
        )}

        {/* DPI Ladder for PDF */}
        {doc.kind === "pdf" && !exempt && <DpiLadder doc={doc} onChange={onChange} />}
      </div>

      {/* 5. Sticky Action Footer */}
      <div className="mt-auto border-t border-line bg-panel">
        <div className="px-6 py-4">
          {receipt ? (
            <p className="enter num text-[12px] font-medium leading-[1.5] text-ink-2">{receipt}</p>
          ) : (
            <div className="flex items-center justify-between text-[12px] text-ink-2">
              <span className="num truncate font-medium">
                {outputName(doc)} · {bytes(m?.bytes ?? doc.size)}
              </span>
              <span className="shrink-0">{exempt ? "untouched" : "ready"}</span>
            </div>
          )}
          <div className="mt-3 flex gap-2">
            <button
              type="button"
              onClick={onSave}
              disabled={measuring}
              className="flex h-9 flex-1 items-center justify-center rounded-[6px] bg-ink text-[14px] font-medium text-paper transition-colors duration-150 hover:bg-white disabled:opacity-40 cursor-pointer"
            >
              Save
            </button>
            <button
              type="button"
              onClick={onCopy}
              disabled={measuring || exempt || doc.kind === "pdf"}
              title={doc.kind === "pdf" ? "PDFs are saved, not copied" : undefined}
              className="flex h-9 items-center gap-2 rounded-[6px] border border-line-strong bg-raise/50 px-3.5 text-[13px] font-medium text-ink transition-colors duration-150 hover:border-ink-2 hover:bg-raise disabled:opacity-40 cursor-pointer"
            >
              <Copy size={14} strokeWidth={1.75} />
              Copy
            </button>
          </div>
        </div>
      </div>
    </aside>
  );
}

/* Side-by-side probes at native resolution with high contrast labels */
function Probes({ doc }: { doc: Doc }) {
  const [imgs, setImgs] = useState<{ detail: string; smooth: string } | null>(null);
  const url = doc.measure?.url;

  useEffect(() => {
    let dead = false;
    setImgs(null);
    if (!url || !doc.bitmap) return;
    (async () => {
      try {
        const blob = await (await fetch(url)).blob();
        const p = await probes(doc.bitmap!, blob);
        if (!dead) setImgs(p);
      } catch {
        /* ignore */
      }
    })();
    return () => {
      dead = true;
      setImgs(null);
    };
  }, [url, doc.bitmap]);

  return (
    <div className="px-6 pb-4 pt-2">
      <div className="grid grid-cols-2 gap-3">
        {[
          { key: "detail" as const, label: "fine detail" },
          { key: "smooth" as const, label: "smooth gradient" },
        ].map((p) => (
          <div key={p.key}>
            <div className="checker relative overflow-hidden rounded-[6px] border border-line-strong shadow-sm">
              {imgs ? (
                <img src={imgs[p.key]} alt="" className="block h-[116px] w-full object-cover" />
              ) : (
                <div className="h-[116px] w-full" />
              )}
              <span className="num absolute left-1.5 top-1.5 rounded-[3px] bg-panel/90 border border-line-strong px-1.5 py-0.5 text-[10px] font-medium text-ink">
                src
              </span>
              <span className="num absolute right-1.5 top-1.5 rounded-[3px] bg-panel/90 border border-line-strong px-1.5 py-0.5 text-[10px] font-medium text-accent">
                out
              </span>
            </div>
            <p className="num mt-2 text-[12px] font-medium text-ink-2">{p.label}</p>
          </div>
        ))}
      </div>
    </div>
  );
}

/* Size against quality curve with high contrast lines and markers */
function CurveStrip({ doc }: { doc: Doc }) {
  const raw = [...doc.curve!].sort((a, b) => a.q - b.q);
  const q = doc.measure?.quality ?? doc.settings.quality;
  const real = doc.measure?.bytes;

  const anchor = real != null ? estimateBytes(raw, q) : null;
  const k = anchor && real ? real / anchor : 1;
  const points = raw.map((p) => ({ q: p.q, bytes: p.bytes * k }));
  const at = real ?? estimateBytes(points, q) ?? 0;
  const max = Math.max(...points.map((p) => p.bytes), at);
  const min = Math.min(0, Math.min(...points.map((p) => p.bytes)));

  const w = 330;
  const h = 76;
  const pad = 4;
  const x = (qq: number) => pad + qq * (w - pad * 2);
  const y = (b: number) => h - pad - ((b - min) / Math.max(1, max - min)) * (h - pad * 2);
  const line = points
    .map((p, i) => `${i === 0 ? "M" : "L"}${x(p.q).toFixed(1)} ${y(p.bytes).toFixed(1)}`)
    .join(" ");
  const area = `${line} L${x(points[points.length - 1].q).toFixed(1)} ${h - pad} L${x(points[0].q).toFixed(1)} ${h - pad} Z`;

  const ceiling = doc.settings.ceiling;
  const ceilingAt = ceiling && ceiling <= max ? y(ceiling) : null;

  return (
    <div className="px-6 pb-4 pt-2">
      <div className="flex items-baseline justify-between gap-3">
        <span className="tag text-ink-2">curve</span>
        <span className="num text-[12px] font-medium text-ink-2">
          {bytes(at)} at {Math.round(q * 100)}%
          {ceiling ? ` · ${bytes(ceiling)} cap` : ""}
        </span>
      </div>
      <svg viewBox={`0 0 ${w} ${h}`} className="mt-2 w-full overflow-visible" aria-hidden>
        {[0.25, 0.5, 0.75].map((f) => (
          <line
            key={f}
            x1={pad}
            x2={w - pad}
            y1={pad + (h - pad * 2) * f}
            y2={pad + (h - pad * 2) * f}
            stroke="rgba(240,235,226,0.12)"
            strokeWidth="1"
          />
        ))}
        <path d={area} fill="rgba(157,197,232,0.12)" />
        <path
          d={line}
          fill="none"
          stroke="rgba(240,235,226,0.8)"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
        {ceilingAt !== null && (
          <line
            x1={pad}
            x2={w - pad}
            y1={ceilingAt}
            y2={ceilingAt}
            stroke="var(--color-accent)"
            strokeWidth="1.25"
            strokeDasharray="4 4"
            opacity="0.9"
          />
        )}
        <line
          x1={x(q)}
          x2={x(q)}
          y1={y(at)}
          y2={h - pad}
          stroke="var(--color-accent)"
          strokeWidth="1.25"
          opacity="0.5"
        />
        <circle cx={x(q)} cy={y(at)} r="3.5" fill="var(--color-accent)" />
        <circle cx={x(q)} cy={y(at)} r="7" fill="var(--color-accent)" opacity="0.25" />
      </svg>
    </div>
  );
}

/* DPI resolution ladder for PDF files */
function DpiLadder({ doc, onChange }: { doc: Doc; onChange: (p: Partial<Settings>) => void }) {
  const rows = [72, 150, 300, 600];
  const active = doc.measure?.dpi ?? doc.settings.dpi;

  return (
    <div className="px-6 pb-4 pt-2">
      <div className="flex items-baseline justify-between">
        <span className="tag text-ink-2">resolution</span>
        <span className="num text-[12px] font-medium text-ink-3">size per rung</span>
      </div>
      <div className="mt-2 border-t border-line">
        {rows.map((d) => {
          const size = doc.measure?.pageCost
            ? pdfBytesFromCost(doc.measure.pageCost, doc.pages ?? 1, d, doc.settings.quality)
            : estimatePdfBytes(doc.size, d, doc.settings.quality);
          const isActive = d === active;
          return (
            <button
              key={d}
              type="button"
              onClick={() => onChange({ dpi: d, pinned: true })}
              className={`flex w-full items-center gap-3 border-b border-line py-2 pl-2 pr-1 text-left transition-colors duration-150 cursor-pointer ${
                isActive ? "bg-raise font-semibold" : "hover:bg-raise/50"
              }`}
            >
              <span
                className={`h-3.5 w-0.5 rounded-full ${isActive ? "bg-accent" : "bg-transparent"}`}
                aria-hidden
              />
              <span
                className={`num w-9 text-[13px] font-medium ${isActive ? "text-ink" : "text-ink-2"}`}
              >
                {d}
              </span>
              <span className="flex-1 text-[12px] text-ink-2">{rungNote(d)}</span>
              <span
                className={`num text-[13px] font-medium ${isActive ? "text-ink" : "text-ink-2"}`}
              >
                {bytes(size)}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

function rungNote(dpi: number) {
  if (dpi === 72) return "screen only";
  if (dpi === 150) return "readable, compact";
  if (dpi === 300) return "print ready";
  return "fine archival print";
}

function outputName(doc: Doc) {
  const base = doc.name.replace(/\.[^.]+$/, "");
  if (doc.kind === "pdf") return `${base}.optimized.pdf`;
  const ext = doc.settings.format === "jpeg" ? "jpg" : doc.settings.format;
  return `${base}.optimized.${ext}`;
}
