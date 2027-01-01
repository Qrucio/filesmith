import { VideoSettings } from "./VideoSettings";
import { useState, type ReactNode } from "react";
import { frames } from "../lib/audio-edits";
import { AudioSettings } from "./AudioSettings";
import { Presets } from "./Presets";
import { ChevronDown, Percent, RotateCcw, X } from "lucide-react";
import { bytes, formatLabel, mimeFor, KB, MB, parseSize, sliderLimit, type SizeUnit } from "../lib/format";
import { haptic } from "../lib/haptics";
import { imageBounds } from "../lib/image-fit";
import { outputFormat, settingsFor } from "../lib/conversion";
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
  const [expanded, setExpanded] = useState(false);
  const ratio = value && size ? (value * 100) / size : 100;
  // Recover the thumb position after rounding a slider target down.
  const tick = Math.ceil(ratio);
  const percent =
    value && ratio < 100
      ? Math.max(1, Math.min(99, sliderLimit(size, tick) === value ? tick : Math.round(ratio)))
      : 100;
  const [draft, setDraft] = useState<string>();
  const [invalid, setInvalid] = useState(false);
  const [emptyUnit, setEmptyUnit] = useState<SizeUnit>("KB");
  const unit = value ? (value >= MB ? "MB" : "KB") : emptyUnit;
  const current = value ? String(value / (unit === "MB" ? MB : KB)) : "";

  function setLimit(next: number | null, preferredUnit?: SizeUnit) {
    setDraft(undefined);
    setInvalid(false);
    setEmptyUnit(preferredUnit ?? "KB");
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
        <div className="limit-entry">
          <div
            className="text-field limit"
            onBlur={(e) => {
              if (draft !== undefined && !e.currentTarget.contains(e.relatedTarget)) commit(draft, unit);
            }}
          >
            <input
              id="limit"
              type="text"
              placeholder="No limit"
              inputMode="decimal"
              aria-invalid={invalid}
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
                onClick={() => {
                  haptic.tap();
                  setLimit(null);
                }}
              >
                <X size={14} />
              </button>
            )}
            <div className="limit-unit" role="group" aria-label="Size limit unit">
              {(["KB", "MB"] as const).map((choice) => (
                <button
                  type="button"
                  key={choice}
                  aria-pressed={unit === choice}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    haptic.tap();
                    commit(draft ?? current, choice);
                  }}
                >
                  {choice}
                </button>
              ))}
            </div>
          </div>
          <button
            className="icon"
            title="Adjust by percentage"
            aria-label="Adjust by percentage"
            aria-expanded={expanded}
            aria-controls="limit-slider"
            onClick={() => {
              haptic.tap();
              setExpanded(!expanded);
            }}
          >
            <Percent />
          </button>
        </div>
      </div>
      <div id="limit-slider" hidden={!expanded}>
        <input
          type="range"
          aria-label="Target size"
          min={1}
          max={100}
          value={percent}
          aria-valuetext={value ? `${current} ${unit}` : "No limit"}
          style={{ backgroundSize: value === null ? "0% 100%" : ((percent - 1) / 99) * 100 + "% 100%" }}
          onChange={(e) => {
            const val = Number(e.target.value);
            if (val === 1 || val === 100) haptic.snap();
            else if (val % 10 === 0) haptic.tick();
            setLimit(sliderLimit(size, val));
          }}
        />
        <div className="line size-scale">
          <small>
            {value
              ? value < size
                ? (ratio < 1 ? "<1" : percent) +
                  "% of " +
                  (batch ? "largest file" : edited ? "edited" : "original")
                : "Custom limit"
              : "No limit"}
          </small>
          <small>
            {batch ? "Largest" : edited ? "Edited" : "Original"} · {bytes(size)}
          </small>
        </div>
      </div>
      {invalid && (
        <p className="bad" role="alert">
          Enter a positive size, such as 750 KB.
        </p>
      )}
    </div>
  );
}

function FileSettings({
  mixed,
  label,
  format,
  children,
}: {
  mixed: boolean;
  label: string;
  format?: string;
  children: ReactNode;
}) {
  if (!mixed) return children;
  return (
    <details className="settings-group">
      <summary className="line" onClick={() => haptic.tap()}>
        <span>{label}</span>
        <span>
          {format ? formatLabel(format) : "Auto"}
          <ChevronDown size={16} />
        </span>
      </summary>
      <div className="settings-fields">{children}</div>
    </details>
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
  const [invalid, setInvalid] = useState(false);
  function commit() {
    if (draft === undefined) return;
    const trimmed = draft.trim();
    if (!trimmed) {
      setInvalid(false);
      change(null);
      setDraft(undefined);
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setInvalid(true);
      setDraft(undefined);
      return;
    }
    setInvalid(false);
    const value = Math.min(max ?? 65535, Math.floor(parsed));
    change(value > 0 && value !== max ? value : null);
    setDraft(undefined);
  }
  return (
    <div className="control resize-control">
      <div className="line">
        <label htmlFor="edge">Longest side</label>
        <div className="text-field">
          <input
            id="edge"
            type="number"
            min="1"
            max={max ?? 65535}
            inputMode="numeric"
            aria-invalid={invalid}
            placeholder={max ? String(max) : "No limit"}
            onFocus={(e) => e.target.select()}
            value={draft ?? edge ?? ""}
            onChange={(e) => {
              setInvalid(false);
              setDraft(e.target.value);
            }}
            onBlur={commit}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
              if (e.key === "Escape") {
                setInvalid(false);
                setDraft(undefined);
              }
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
      {invalid && (
        <p className="bad" role="alert">
          Enter a positive pixel size.
        </p>
      )}
    </div>
  );
}

interface Props {
  preferences: Preferences;
  onChange: (next: Preferences) => void;
  onReset: () => void;
  onClose?: () => void;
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
  onClose,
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
  const knownFormat = preferences.format ?? info?.format ?? formats.find((f) => mimeFor(f) === doc?.file.type);
  const extension = doc?.file.name.match(/^.+\.([^.]+)$/)?.[1].toUpperCase();
  const mixed = [images, pdfs, audio, video].filter(Boolean).length > 1;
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
    ? "Fit to size"
    : !compressActive
      ? "Off"
      : manual
        ? "Custom"
        : pdfOnly
          ? modes[pdfMode]
          : "Automatic";
  const showSource = doc?.result ? doc.result.original : !compressActive;
  const formatHint = showSource
    ? extension && `Source · ${extension}`
    : doc?.result && !doc.result.blockedReason
      ? `Auto · ${formatLabel(outputFormat(doc))}`
      : undefined;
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
          onChange={(e) => {
            const val = Number(e.target.value);
            if (val === 5 || val === 100) haptic.snap();
            else if (val % 10 === 0) haptic.tick();
            set({ [pdf ? "pdfQuality" : "quality"]: val / 100 });
          }}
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
            onClick={() => {
              haptic.tap();
              onReset();
            }}
          >
            <RotateCcw size={15} />
          </button>
          {onClose && (
            <button
              className="icon"
              title="Close save options"
              aria-label="Close save options"
              onClick={() => {
                haptic.tap();
                onClose();
              }}
            >
              <X size={16} />
            </button>
          )}
        </div>
      </div>
      <button
        type="button"
        aria-label="Compress"
        aria-describedby="compression-mode"
        className="compress-toggle"
        aria-pressed={compressActive}
        onClick={() => {
          haptic.tap();
          if (compressActive) {
            onChange({
              ...preferences,
              compress: undefined,
              video: preferences.video && { ...preferences.video, kbps: undefined, quality: undefined },
              ceiling: undefined,
              quality: undefined,
              pdfQuality: undefined,
              bitrate: undefined,
              pdfMode: !pdfOnly && preferences.pdfMode === "lossless" ? "lossless" : undefined,
            });
          } else {
            set({ compress: true });
          }
        }}
      >
        Compression
        <small id="compression-mode">{subtitle}</small>
        <span className="switch-track" aria-hidden="true" />
      </button>
      <Limit
        batch={!doc}
        edited={edited}
        size={limitSize}
        value={ceiling}
        change={(value) => set({ ceiling: value })}
      />
      {images && (
        <FileSettings mixed={mixed} label="Images" format={preferences.format}>
          <div className="control">
            <div className="line">
              <span>Image format</span>
              {chosen === "auto" && info && formatHint && <small>{formatHint}</small>}
            </div>
            <div className="options formats" role="group" aria-label="Output format">
              {(["auto", ...formats] as const).map((f) => (
                <button
                  key={f}
                  aria-pressed={chosen === f}
                  onClick={() => {
                    if (chosen !== f) haptic.tap();
                    set({
                      format: f === "auto" ? undefined : f,
                      // PNG has no quality slider. Don't carry a hidden lossy setting into it.
                      quality: f === "png" ? undefined : preferences.quality,
                    });
                  }}
                >
                  {f === "auto" ? "Auto" : formatLabel(f)}
                </button>
              ))}
            </div>
            {(knownFormat ?? format) === "jpeg" && (info?.hasAlpha || (!doc && chosen === "jpeg")) && (
              <p className="warning">JPEG fills transparent areas with white.</p>
            )}
          </div>
          {(ceiling || resizeRequired) && (
            <div className="detail resize-toggle">
              <label>
                <input
                  type="checkbox"
                  checked={!settings.keepDimensions}
                  onChange={(e) => {
                    haptic.tap();
                    set({ keepDimensions: !e.target.checked });
                  }}
                />
                Allow resizing to fit
              </label>
            </div>
          )}
          {qualityControl(false)}
          <Resize
            edge={maxEdge}
            max={info && Math.max(info.width, info.height)}
            change={(value) => set({ maxEdge: value })}
          />
          <div className="detail">
            <label>
              <input
                type="checkbox"
                checked={settings.reencode}
                onChange={(e) => {
                  haptic.tap();
                  set({ reencode: e.target.checked });
                }}
              />
              {pdfs ? "Always re-encode images" : "Always re-encode"}
            </label>
            <p>Removes image metadata.</p>
          </div>
        </FileSettings>
      )}
      {pdfs ? (
        <details className="settings-group pdf-advanced" key={doc?.id ?? "batch"}>
          <summary className="line" onClick={() => haptic.tap()}>
            <span>{mixed ? "PDFs" : "PDF options"}</span>
            <span className={pdfChoice === "raster" ? "warning" : undefined}>
              {pdfChoice === "off" ? (mixed ? "Off" : "Mode & resolution") : modes[pdfMode]}{" "}
              <ChevronDown size={16} />
            </span>
          </summary>
          <div className="settings-fields">
            <div className="control">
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
                    onClick={() => {
                      if (mode !== pdfChoice) haptic.tap();
                      set({ pdfMode: mode, ...(mode === "lossless" ? {} : { compress: true }) });
                    }}
                  >
                    {modes[mode]}
                  </button>
                ))}
              </div>
              <p id="pdf-note" aria-live="polite" className={pdfChoice === "raster" ? "warning" : undefined}>
                {pdfChoice === "off" && "Choose a mode to enable compression."}
                {pdfChoice === "smart" && "Optimizes photos and fonts. Keeps text, links and forms."}
                {pdfChoice === "lossless" && "Preserves image quality."}
                {pdfChoice === "raster" &&
                  "Converts pages to images. Searchable text, links and forms are lost."}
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
                  <select
                    id="dpi"
                    value={dpi}
                    onChange={(e) => {
                      haptic.tap();
                      set({ dpi: Number(e.target.value) });
                    }}
                  >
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
      {audio && (
        <FileSettings mixed={mixed} label="Audio" format={preferences.audioFormat}>
          <AudioSettings doc={doc} prefs={preferences} set={set} compress={compressActive} />
        </FileSettings>
      )}
      {video && (
        <FileSettings mixed={mixed} label="Video" format={preferences.video?.format}>
          <VideoSettings doc={doc} prefs={preferences} set={set} />
        </FileSettings>
      )}
    </div>
  );
}
