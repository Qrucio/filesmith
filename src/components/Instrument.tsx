import { useEffect, useRef, useState } from "react";
import {
  Archive,
  AlertTriangle,
  ArrowRight,
  Check,
  Copy,
  Download,
  LoaderCircle,
  Pencil,
  X,
} from "lucide-react";
import { timecode } from "../lib/audio-edits";
import { bytes, change, formatLabel } from "../lib/format";
import { autoFormatChange, changedFormat, outputFormat, outputName, sourceLabel } from "../lib/conversion";
import type { Doc, Preferences } from "../lib/types";
import { download, safeName, zipFiles } from "../lib/export";
import { haptic } from "../lib/haptics";
import { Controls } from "./Controls";
import { FormatChange } from "./FormatChange";

function ResultSummary({ doc, onChange }: Pick<Props, "doc" | "onChange">) {
  const { file, result, preferences, error } = doc;
  const blockedReason = result?.blockedReason;
  const prevBlocked = useRef<string | undefined>(blockedReason);
  useEffect(() => {
    if (blockedReason && blockedReason !== prevBlocked.current) {
      haptic.warning();
    }
    prevBlocked.current = blockedReason;
  }, [blockedReason]);
  if (error)
    return (
      <div className="result failure" role="alert">
        <AlertTriangle />
        <span>{error}</span>
      </div>
    );
  if (!result)
    return (
      <div className="result busy" role="status">
        <LoaderCircle className="spin" size={20} />
        <span>{doc.progress || (doc.info ? "Updating…" : "Reading file…")}</span>
      </div>
    );
  const source = autoFormatChange(doc);
  const size = result.blockedBytes ?? result.blob.size;
  const format = outputFormat(doc);
  const requestedCompression =
    preferences.compress ||
    preferences.reencode ||
    preferences.video?.kbps ||
    preferences.video?.quality ||
    preferences.pdfMode ||
    preferences.quality ||
    preferences.pdfQuality ||
    preferences.bitrate;
  const originalNote =
    result.pdfNote ||
    (preferences.ceiling
      ? "Already within the limit."
      : requestedCompression
        ? "No size savings at these settings."
        : null);
  const saved = size < file.size;
  const blocked = result.blockedReason;
  const reducedDepth =
    doc.kind === "image" && !result.original && !result.originalSamples && (doc.info?.bitDepth ?? 0) > 8;
  return (
    <div className="result" role="status">
      <div className="line">
        <div className="sizes">
          {(saved || blocked) && (
            <>
              <span>{bytes(file.size)}</span>
              <ArrowRight />
            </>
          )}
          <strong title={`${size.toLocaleString()} bytes`}>{bytes(size)}</strong>
        </div>
        {blocked ? (
          <span className="bad">Over limit</span>
        ) : saved ? (
          <span className="good">{change(file.size, size)}</span>
        ) : (
          <span className="result-state">
            {result.original
              ? "Original kept"
              : changedFormat(doc)
                ? `${sourceLabel(doc)} → ${formatLabel(format)}`
                : "Output size"}
          </span>
        )}
      </div>
      {saved && !blocked && (
        <div className="size-meter">
          <i style={{ transform: `scaleX(${size / file.size})` }} />
        </div>
      )}
      <FormatChange doc={doc} onChange={onChange} />
      {!blocked && result.detailWarning && (
        <p className="warning">
          {doc.kind === "video"
            ? !doc.preferences.video?.height &&
              doc.info?.video &&
              Math.min(doc.info.width, doc.info.height) >= 720 &&
              Math.min(result.width, result.height) === 720
              ? "Tight limit at 720p — lower the resolution or raise the limit for better quality."
              : "This limit may lose fine detail. Lower the resolution or raise the limit."
            : "This limit may lose fine detail. Raise it for better quality."}
        </p>
      )}
      {blocked ? (
        <p className="failure" role="alert">
          <AlertTriangle size={16} />
          <span>{blocked}</span>
        </p>
      ) : result.original ? (
        originalNote && <p>{originalNote}</p>
      ) : result.video ? (
        <p>
          {formatLabel(format)} · {result.width} × {result.height} · {timecode(result.video.duration, 1)}
          {result.video.audio ? (format === "mp4" ? " · AAC" : " · Opus") : " · Silent"}
        </p>
      ) : result.audio ? (
        <p>
          {formatLabel(format)} · {timecode(result.audio.duration, 1)} ·{" "}
          {result.audio.channels === 1 ? "Mono" : "Stereo"} · {result.audio.sampleRate / 1000} kHz
          {result.audio.bitrate ? " · " + result.audio.bitrate + " kbps" : ""}
        </p>
      ) : doc.kind === "pdf" ? (
        <p>
          {doc.info?.pages} {doc.info?.pages === 1 ? "page" : "pages"} ·{" "}
          {doc.pdfEdits?.some((e) => e.type === "redact")
            ? result.pdfMode === "raster"
              ? "Redacted · Image-only PDF"
              : "Redacted PDF"
            : doc.pdfEdits?.length
              ? result.pdfMode === "raster"
                ? "Edited · Image-only PDF"
                : "Edited PDF"
              : result.pdfMode === "raster"
                ? `Image-only · ${result.dpi} DPI · ${Math.round(result.quality! * 100)}% quality`
                : result.imagesOptimized
                  ? `${result.imagesOptimized} ${result.imagesOptimized === 1 ? "image" : "images"} optimized`
                  : "Lossless compression"}
          {result.pdfNote && ` · ${result.pdfNote}`}
        </p>
      ) : (
        <p>
          {result.comparedFormats && !result.detailWarning && source
            ? "Best sampled detail"
            : formatLabel(format)}{" "}
          · {result.width} × {result.height} px ·{" "}
          {result.paletteSize
            ? `Indexed · ${result.paletteSize} colors`
            : result.lossless
              ? "Lossless compression"
              : format === "png"
                ? reducedDepth
                  ? "8-bit PNG"
                  : "Lossless encoding"
                : `${Math.round(result.quality! * 100)}% quality`}
        </p>
      )}
    </div>
  );
}

export function RenameInput({
  name,
  ariaLabel,
  className = "rename",
  onChange,
  onDone,
}: {
  name: string;
  ariaLabel: string;
  className?: string;
  onChange: (stem: string) => void;
  onDone: () => void;
}) {
  const [{ initial, ext }] = useState(() => {
    const dot = name.lastIndexOf(".");
    return dot > 0 ? { initial: name.slice(0, dot), ext: name.slice(dot) } : { initial: name, ext: "" };
  });
  const [value, setValue] = useState(initial);
  const edited = useRef(false);
  const skipBlur = useRef(false);
  const strip = (text: string) =>
    ext && text.toLowerCase().endsWith(ext.toLowerCase()) ? text.slice(0, -ext.length) : text;

  return (
    <div className={className}>
      <input
        autoFocus
        aria-label={ariaLabel}
        value={value}
        onFocus={(e) => e.target.select()}
        onChange={(e) => {
          const next = e.target.value;
          edited.current = true;
          setValue(next);
          onChange(strip(next.trim()));
        }}
        onBlur={() => {
          if (skipBlur.current) {
            skipBlur.current = false;
            return;
          }
          onDone();
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.stopPropagation();
            e.currentTarget.blur();
          } else if (e.key === "Escape") {
            e.stopPropagation();
            skipBlur.current = true;
            if (edited.current) onChange(initial);
            onDone();
          }
        }}
      />
      {ext}
    </div>
  );
}

export function Filename({ name, onRename }: { name: string; onRename: (stem: string) => void }) {
  const [editing, setEditing] = useState(false);
  return !editing ? (
    <button
      className="filename quiet"
      title="Rename output"
      aria-label={`Rename ${name}`}
      onClick={() => {
        haptic.tap();
        setEditing(true);
      }}
    >
      <span className="truncate">{name}</span>
      <Pencil size={14} />
    </button>
  ) : (
    <RenameInput
      name={name}
      ariaLabel="Output filename"
      onChange={onRename}
      onDone={() => setEditing(false)}
    />
  );
}

function ArchiveButton({ doc }: { doc: Doc }) {
  const controller = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => () => controller.current?.abort(), []);

  async function saveZip() {
    if (!doc.result) return;
    haptic.tap();
    const { signal } = (controller.current = new AbortController());
    setError("");
    setBusy(true);
    const name = outputName(doc);
    try {
      const zip = await zipFiles([{ blob: doc.result.blob, name }], signal, () => {});
      if (!signal.aborted) {
        download(zip, safeName(name.replace(/\.[^.]+$/, ""), "zip"));
        haptic.success();
      }
    } catch (err) {
      if (!signal.aborted) {
        haptic.warning();
        setError(err instanceof Error ? err.message : "Couldn't create the ZIP.");
      }
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }

  return (
    <>
      <button
        className="icon"
        aria-label="Download as ZIP"
        title="Download as ZIP"
        disabled={!doc.result || !!doc.result.blockedReason || busy}
        onClick={saveZip}
      >
        {busy ? <LoaderCircle className="spin" /> : <Archive />}
      </button>
      {error && (
        <p className="bad" role="alert">
          {error}
        </p>
      )}
    </>
  );
}

interface Props {
  doc: Doc;
  onChange: (prefs?: Preferences) => void;
  onRename: (stem: string) => void;
  multiple: boolean;
  onSave: () => void;
  onCopy: () => Promise<boolean> | boolean | void;
  onRemove: () => void;
  onClose?: () => void;
}

function CopyButton({ onCopy, disabled }: { onCopy: Props["onCopy"]; disabled: boolean }) {
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1300);
    return () => window.clearTimeout(timer);
  }, [copied]);

  return (
    <button
      className="secondary"
      title="Copy output image as PNG"
      data-copied={copied || undefined}
      onClick={async () => {
        if (inFlight.current) return;
        inFlight.current = true;
        setBusy(true);
        try {
          if (await onCopy()) setCopied(true);
        } finally {
          inFlight.current = false;
          setBusy(false);
        }
      }}
      disabled={disabled || busy}
    >
      {busy ? <LoaderCircle className="spin" /> : copied ? <Check /> : <Copy />}
      Copy
    </button>
  );
}

export function Instrument({ doc, onChange, onSave, onCopy, onRename, multiple, onRemove, onClose }: Props) {
  return (
    <aside className="inspector">
      <div className="inspector-body">
        {doc.error && !doc.info ? (
          <>
            {onClose && (
              <div className="controls">
                <div className="line controls-heading">
                  <h2>Output settings</h2>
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
                </div>
              </div>
            )}
            <div className="actions">
              <button
                className="secondary"
                onClick={() => {
                  haptic.tap();
                  onRemove();
                }}
              >
                Remove file
              </button>
            </div>
          </>
        ) : (
          <Controls
            preferences={doc.preferences}
            doc={doc}
            onChange={onChange}
            onReset={() => onChange()}
            onClose={onClose}
            video={doc.kind === "video"}
            audio={doc.kind === "audio"}
            images={doc.kind === "image"}
            pdfs={doc.kind === "pdf"}
            dirty={doc.pinned}
          />
        )}
        {multiple && doc.pinned && <p className="pin-note">Custom settings. Reset to follow the batch.</p>}
      </div>
      <ResultSummary doc={doc} onChange={onChange} />
      <div className="actions">
        {doc.info && (
          <div className="line output-name">
            <Filename name={outputName(doc)} onRename={onRename} />
            <ArchiveButton key={doc.revision} doc={doc} />
          </div>
        )}
        <div className="dock-summary" aria-hidden="true">
          {doc.error ? (
            <span className="bad">{doc.error}</span>
          ) : !doc.result ? (
            <span>{doc.progress || (doc.info ? "Updating…" : "Reading file…")}</span>
          ) : doc.result.blockedReason ? (
            <span className="bad">
              Over limit · {bytes(doc.result.blockedBytes ?? doc.result.blob.size)}
            </span>
          ) : doc.result.blob.size < doc.file.size ? (
            <span>
              {bytes(doc.file.size)} → <strong>{bytes(doc.result.blob.size)}</strong> ·{" "}
              <span className="good">{change(doc.file.size, doc.result.blob.size)}</span>
            </span>
          ) : doc.result.original ? (
            <span>
              <strong>{bytes(doc.result.blob.size)}</strong> · Original
            </span>
          ) : (
            <span>
              <strong>{bytes(doc.result.blob.size)}</strong>
            </span>
          )}
        </div>
        <div className="action-row">
          <button
            className={doc.result?.original ? "secondary" : "primary"}
            onClick={onSave}
            disabled={!doc.result || !!doc.result.blockedReason}
          >
            <Download />
            {doc.result?.original && !doc.result.blockedReason ? "Download original" : "Download"}
          </button>
          {doc.kind === "image" && (
            <CopyButton
              key={`${doc.id}:${doc.revision}`}
              onCopy={onCopy}
              disabled={!doc.result || !!doc.result.blockedReason}
            />
          )}
        </div>
      </div>
    </aside>
  );
}
