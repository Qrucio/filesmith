import { VideoSettings } from "./VideoSettings";
import { useState } from "react";
import { frames } from "../lib/audio-edits";
import { AudioSettings } from "./AudioSettings";
import { Presets } from "./Presets";
import { ChevronDown, Minimize2, RotateCcw, X } from "lucide-react";
import { bytes, formatLabel, KB, MB, parseSize, sliderLimit, type SizeUnit } from "../lib/format";
import { imageBounds } from "../lib/image-fit";
import { settingsFor } from "../lib/conversion";
import type { Doc, Format, Preferences } from "../lib/types";

const modes = { smart: "Automatic", lossless: "Lossless", raster: "Rasterize" };
const formats: Format[] = ["png", "jpeg", "webp", "avif"];

function Limit({
  value,
  change,
  size,
  batch,
  edited,
}: {
  value: number | null;
  change: (size: number | null) => void;
  size: number;
  batch: boolean;
  edited?: boolean;
}) {
  const ratio = value && size ? (value * 100) / size : 100;
  // Recover the thumb position after rounding a slider target down.
  const tick = Math.ceil(ratio);
  const percent = value && ratio < 100
    ? Math.max(1, Math.min(99, sliderLimit(size, tick) === value ? tick : Math.round(ratio)))
    : 100;
  const [draft, setDraft] = useState<string>();
  const [invalid, setInvalid] = useState(false);
  const [emptyUnit, setEmptyUnit] = useState<SizeUnit>();
  const unit = value ? (value >= MB ? "MB" : "KB") : emptyUnit ?? (size >= MB ? "MB" : "KB");
  const current = value ? String(value / (unit === "MB" ? MB : KB)) : "";

  function setLimit(next: number | null, preferredUnit?: SizeUnit) {
    setDraft(undefined);
    setInvalid(false);
    setEmptyUnit(next ? undefined : preferredUnit);
    if (value !== next) change(next);
  }
  function commit(input: string, selected: SizeUnit) {
    const next = parseSize(input, selected);
    if (input.trim() && !next) {
      setInvalid(true);
      setDraft(undefined);
    } else setLimit(next, selected);
  }
  return (
    <div className="control size-control">
      <div className="line">
        <label htmlFor="limit">Size limit{batch ? " per file" : ""}</label>
        <div
          className="text-field limit"
          onBlur={(e) => {
            if (draft !== undefined && !e.currentTarget.contains(e.relatedTarget)) commit(draft, unit);
          }}
        >
          <input
            id="limit"
            type="text"
            placeholder="Set a limit"
            title="Enter a number in the selected unit or type a size such as 750 KB or 1.5 MB"
            value={draft ?? current}
            autoComplete="off"
            onFocus={(e) => e.target.select()}
            onChange={(e) => {
              setInvalid(false);
              setDraft(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
              if (e.key === "Escape") {
                setDraft(undefined);
                setInvalid(false);
              }
            }}
          />
          {value && (
            <button
              className="icon"
              title="Remove size limit"
              aria-label="Remove size limit"
              onClick={() => setLimit(null)}
            >
              <X size={14} />
            </button>
          )}
          <div className="limit-unit">
            <select
              aria-label="Size limit unit"
              value={unit}
              onChange={(e) => commit(draft ?? current, e.target.value as SizeUnit)}
            >
              <option value="KB">KB</option>
              <option value="MB">MB</option>
            </select>
            <ChevronDown size={14} />
          </div>
        </div>
      </div>
      <input
        type="range"
        aria-label="Target size"
        min={1}
        max={100}
        value={percent}
        aria-valuetext={value ? `${current} ${unit}` : "No limit"}
        style={{ backgroundSize: value === null ? "0% 100%" : ((percent - 1) / 99) * 100 + "% 100%" }}
        onChange={(e) => setLimit(sliderLimit(size, Number(e.target.value)))}
      />
      <div className="line size-scale">
        <small>
          {value
            ? value < size
              ? (ratio < 1 ? "<1" : percent) +
                "% of " +
                (batch ? "largest file" : edited ? "edited" : "original")
              : "Custom limit"
            : "Smaller"}
        </small>
        <small>
          {batch ? "Largest" : edited ? "Edited" : "Original"} · {bytes(size)}
        </small>
      </div>
      {invalid && (
        <p className="bad" role="alert">
          Limit unchanged. Enter a size like 750 KB or 1.5 MB.
        </p>
      )}
    </div>
  );
}

function Resize({
  edge,
  max,
  change,
}: {
  edge: number | null;
  max?: number;
  change: (edge: number | null) => void;
}) {
  const [draft, setDraft] = useState<string>();
  function commit() {
    if (draft === undefined) return;
    const value = Math.min(max ?? 65535, Math.floor(Number(draft)));
    change(value > 0 && value !== max ? value : null);
    setDraft(undefined);
  }
  return (
    <div className="line">
      <label htmlFor="edge">Longest side</label>
      <div className="text-field">
        <input
          id="edge"
          type="number"
          min="1"
          max={max ?? 65535}
          inputMode="numeric"
          placeholder={max ? String(max) : "No limit"}
          onFocus={(e) => e.target.select()}
          value={draft ?? edge ?? ""}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Enter") e.currentTarget.blur();
            if (e.key === "Escape") setDraft(undefined);
          }}
        />
        <span>px</span>
        {edge && (
          <button className="icon" aria-label="Use original dimensions" onClick={() => change(null)}>
            <X size={14} />
          </button>
        )}
      </div>
    </div>
  );
}

interface Props {
  preferences: Preferences;
  onChange: (next: Preferences) => void;
  onReset: () => void;
  doc?: Doc;
  batchMax?: number;
  video: boolean;
  audio: boolean;
  images: boolean;
  pdfs: boolean;
  dirty: boolean;
}

export function Controls({
  preferences,
  onChange,
  onReset,
  doc,
  batchMax,
  video,
  audio,
  images,
  pdfs,
  dirty,
}: Props) {
  const info = doc?.info;
  const settings = settingsFor(preferences, info, pdfs && !images);
  const { ceiling, format, dpi, quality, maxEdge, pdfMode } = settings;
  const set = (patch: Preferences) => onChange({ ...preferences, ...patch });
  const resizeRequired =
    images &&
    info &&
    imageBounds(info.width, info.height, {
      ...settings,
      indexedPng: !preferences.format && format === "png",
      keepDimensions: false,
    }).resizeReason;
  const guessedFormat =
    doc?.file.type === "image/png"
      ? "png"
      : doc?.file.type === "image/webp"
        ? "webp"
        : doc?.file.type === "image/avif"
          ? "avif"
          : doc?.file.type === "image/jpeg"
            ? "jpeg"
            : undefined;
  const knownFormat = preferences.format ?? info?.format ?? guessedFormat;
  const extension = doc?.file.name.match(/^.+\.([^.]+)$/)?.[1].toUpperCase();
  const pdfOnly = pdfs && !images && !audio && !video;
  const manual = !!(
    (video && (preferences.video?.kbps || preferences.video?.quality)) ||
    (images && preferences.quality !== undefined) ||
    (pdfs && preferences.pdfMode !== "lossless" && preferences.pdfQuality !== undefined) ||
    (audio && preferences.bitrate !== undefined)
  );
  const compressActive = !!(
    manual ||
    preferences.compress ||
    ceiling ||
    (pdfs && preferences.pdfMode && (pdfOnly || preferences.pdfMode !== "lossless"))
  );
  const subtitle = ceiling
    ? bytes(ceiling)
    : !compressActive
      ? "One-click auto"
      : manual
        ? "Custom"
        : pdfOnly
          ? modes[pdfMode]
          : "Automatic";
  const showSource = doc?.result ? doc.result.original : !compressActive;
  const formatHint = showSource
    ? extension && `Source · ${extension}`
    : `Auto · ${formatLabel(format)}`;
  const pdfChoice = preferences.pdfMode ?? (preferences.compress || ceiling ? "smart" : "off");
  const adjustablePdf =
    pdfs && pdfChoice !== "off" && pdfMode !== "lossless" && !doc?.result?.noEligibleImages;
  const adjustableImage =
    images &&
    (compressActive ||
      settings.reencode ||
      (!!preferences.format && preferences.format !== info?.sourceFormat)) &&
    (doc ? !!knownFormat && knownFormat !== "png" : preferences.format !== "png");
  const chosen = preferences.format ?? "auto";

  function qualityControl(pdf: boolean) {
    if (ceiling || !(pdf ? adjustablePdf : adjustableImage)) return null;
    const value = pdf ? settingsFor(preferences, info, true).quality : (doc?.result?.quality ?? quality);
    const percent = Math.round(value * 100);
    const id = pdf ? "pdf-quality" : "quality";
    return (
      <div className="control">
        <div className="line">
          <label htmlFor={id}>
            {pdf ? (pdfMode === "smart" ? "Embedded image quality" : "Page quality") : "Quality"}
          </label>
          <output htmlFor={id}>
            {!pdf && doc?.result?.original
              ? "Original"
              : !pdf && doc?.result?.lossless
                ? "Lossless"
                : !pdf && !doc && !preferences.quality
                  ? "Auto"
                  : `${percent}%`}
          </output>
        </div>
        <input
          type="range"
          id={id}
          min="5"
          max="100"
          step="1"
          value={percent}
          style={{ backgroundSize: `${((percent - 5) / 95) * 100}% 100%` }}
          onChange={(e) => set({ [pdf ? "pdfQuality" : "quality"]: Number(e.target.value) / 100 })}
        />
      </div>
    );
  }

  const audioInfo = doc?.kind === "audio" ? info?.audio : undefined;
  const audioFrames = audioInfo ? frames((doc?.timeline ?? audioInfo.initial).clips) : 0;
  const videoInfo = info?.video;
  const seconds = videoInfo && doc?.timeline ? frames(doc.timeline.clips) : videoInfo?.duration;
  const edited = (!!audioInfo && audioFrames !== audioInfo.length) || seconds !== videoInfo?.duration;
  const limitSize =
    videoInfo && seconds
      ? Math.round((doc!.file.size * seconds) / videoInfo.duration)
      : audioInfo
        ? Math.max(1, Math.round((doc!.file.size * audioFrames) / audioInfo.length))
        : (doc?.file.size ?? batchMax ?? 0);
  return (
    <div className="controls">
      <div className="line controls-heading">
        <h2>{doc ? "Output settings" : "Batch settings"}</h2>
        <div className="line">
          <Presets settings={preferences} apply={onChange} />
          <button
            className="icon"
            disabled={!dirty}
            title="Reset settings"
            aria-label="Reset settings"
            onClick={onReset}
          >
            <RotateCcw size={15} />
          </button>
        </div>
      </div>
      <button
        type="button"
        aria-label="Compress"
        className={`compress-toggle${compressActive ? " active" : ""}`}
        aria-pressed={compressActive}
        onClick={() =>
          compressActive
            ? onChange({
                ...preferences,
                compress: undefined,
                video: preferences.video && { ...preferences.video, kbps: undefined, quality: undefined },
                ceiling: undefined,
                quality: undefined,
                pdfQuality: undefined,
                bitrate: undefined,
                pdfMode: !pdfOnly && preferences.pdfMode === "lossless" ? "lossless" : undefined,
              })
            : set({ compress: true })
        }
      >
        <Minimize2 size={16} />
        <span>{compressActive ? "Compress · On" : "Compress"}</span>
        <small>{subtitle}</small>
      </button>
      <Limit
        batch={!doc}
        edited={edited}
        size={limitSize}
        value={ceiling}
        change={(value) => set({ ceiling: value })}
      />
      {video && <VideoSettings doc={doc} prefs={preferences} set={set} />}
      {audio && <AudioSettings doc={doc} prefs={preferences} set={set} compress={compressActive} />}
      {images && (
        <div className="control">
          <div className="line">
            <span>{pdfs || audio || video ? "Image format" : "Format"}</span>
            {chosen === "auto" && info && formatHint && <small>{formatHint}</small>}
          </div>
          <div className="options formats" role="group" aria-label="Output format">
            {(["auto", ...formats] as const).map((f) => (
              <button
                key={f}
                aria-pressed={chosen === f}
                onClick={() => set({
                  format: f === "auto" ? undefined : f,
                  // PNG has no quality slider. Don't carry a hidden lossy setting into it.
                  quality: f === "png" ? undefined : preferences.quality,
                })}
              >
                {f === "auto" ? "Auto" : formatLabel(f)}
              </button>
            ))}
          </div>
          {(knownFormat ?? format) === "jpeg" && (info?.hasAlpha || (!doc && chosen === "jpeg")) && (
            <p className="warning">JPEG fills transparent areas with white.</p>
          )}
          {knownFormat === "avif" && <p>AVIF takes longer to encode. WebP is faster.</p>}
        </div>
      )}
      {images && (ceiling || resizeRequired) && (
        <div className="detail resize-toggle">
          <label>
            <input
              type="checkbox"
              checked={!settings.keepDimensions}
              onChange={(e) => set({ keepDimensions: !e.target.checked })}
            />
            Allow resizing to fit
          </label>
        </div>
      )}
      {pdfs ? (
        <details className="pdf-advanced" key={doc?.id ?? "batch"}>
          <summary className="line">
            <span>Advanced{images || audio ? " PDF settings" : ""}</span>
            <span className={pdfChoice === "raster" ? "warning" : undefined}>
              {pdfChoice === "off" ? "Off" : modes[pdfMode]} <ChevronDown size={16} />
            </span>
          </summary>
          <div className="pdf-options">
            <div className="control">
              <div className="line">PDF compression</div>
              <div
                className="options formats"
                role="group"
                aria-label="PDF compression"
                aria-describedby="pdf-note"
              >
                {(["smart", "lossless", "raster"] as const).map((mode) => (
                  <button
                    key={mode}
                    aria-pressed={mode === pdfChoice}
                    onClick={() => set({ pdfMode: mode, ...(mode === "lossless" ? {} : { compress: true }) })}
                  >
                    {modes[mode]}
                  </button>
                ))}
              </div>
              <p id="pdf-note" aria-live="polite" className={pdfChoice === "raster" ? "warning" : undefined}>
                {pdfChoice === "off" && "Compression is off. Original quality is preserved unless edited."}
                {pdfChoice === "smart" &&
                  "Removes duplicate font data and optimizes photos while keeping text, links and forms."}
                {pdfChoice === "lossless" && "Compresses the document without changing image quality."}
                {pdfChoice === "raster" &&
                  "Turns pages into images. Removes searchable text, links and forms. Larger results are discarded."}
              </p>
            </div>
            {qualityControl(true)}
            {adjustablePdf && (
              <div className="line">
                <label htmlFor="dpi">
                  {pdfMode === "smart"
                    ? "Max image resolution"
                    : ceiling
                      ? "Max PDF resolution"
                      : "PDF resolution"}
                </label>
                <div className="select">
                  <select id="dpi" value={dpi} onChange={(e) => set({ dpi: Number(e.target.value) })}>
                    {[72, 96, 120, 150, 200, 300].map((n) => (
                      <option key={n} value={n}>
                        {n} DPI
                      </option>
                    ))}
                  </select>
                  <ChevronDown />
                </div>
              </div>
            )}
          </div>
        </details>
      ) : null}
      {qualityControl(false)}
      {images && (
        <Resize
          edge={maxEdge}
          max={info && Math.max(info.width, info.height)}
          change={(value) => set({ maxEdge: value })}
        />
      )}
      {images && (
        <div className="detail">
          <label>
            <input
              type="checkbox"
              checked={settings.reencode}
              onChange={(e) => set({ reencode: e.target.checked })}
            />
            {pdfs ? "Always re-encode images" : "Always re-encode"}
          </label>
          <p>Strips image metadata even if the file fits.</p>
        </div>
      )}
    </div>
  );
}
