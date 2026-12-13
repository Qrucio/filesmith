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
} from "lucide-react";
import { timecode } from "../lib/audio-edits";
import { bytes, change, extFor, formatLabel } from "../lib/format";
import { outputFormat, outputName, sourceLabel } from "../lib/conversion";
import type { Doc, Preferences } from "../lib/types";
import { download, safeName, zipFiles } from "../lib/export";
import { Controls } from "./Controls";

function ResultSummary({ doc }: { doc: Doc }) {
  const { file, result, preferences, error } = doc;
  if (error)
    return (
      <div className="result failure" role="alert">
        <AlertTriangle />
        {error}
      </div>
    );
  if (!result)
    return (
      <div className="result busy" role="status">
        <LoaderCircle className="spin" size={20} />
        {doc.progress || (doc.info ? "Updating…" : "Reading file…")}
      </div>
    );
  const size = result.blockedBytes ?? result.blob.size;
  const format = outputFormat(doc);
  const saved = size < file.size;
  const blocked = result.blockedReason;
  const changedFormat =
    doc.kind !== "pdf" &&
    format !== (doc.info?.video?.format ?? doc.info?.audio?.format ?? doc.info?.sourceFormat);
  const converted = doc.kind === "image" && !result.original && !result.originalSamples;
  const reducedDepth = converted && (doc.info?.bitDepth ?? 0) > 8;
  const resizeNote =
    result.resizeReason &&
    {
      webp: "Resized to WebP’s 16,383 px maximum.",
      canvas: "Resized to fit browser canvas limits.",
      limit: "Resized to meet the limit.",
    }[result.resizeReason];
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
        {saved ? (
          <span className="good">{change(file.size, size)}</span>
        ) : blocked ? (
          <span className="bad">{size === file.size ? "Unchanged" : change(file.size, size)}</span>
        ) : (
          <span className="result-state">
            {result.original
              ? "Original kept"
              : changedFormat
                ? `${sourceLabel(doc)} → ${formatLabel(format)}`
                : "Output size"}
          </span>
        )}
      </div>
      {saved && (
        <div className="size-meter">
          <i style={{ transform: `scaleX(${size / file.size})` }} />
        </div>
      )}
      {blocked && (
        <p className="failure" role="alert">
          <AlertTriangle size={16} />
          <span>{blocked}</span>
        </p>
      )}
      {result.original ? (
        <p>
          {result.pdfNote ||
            (blocked
              ? "Couldn’t reduce further at these settings."
              : preferences.ceiling
                ? "Already within the limit."
                : !preferences.compress &&
                    !preferences.format &&
                    !preferences.maxEdge &&
                    !preferences.reencode &&
                    !preferences.video?.kbps &&
                    !preferences.video?.quality &&
                    !preferences.audioFormat &&
                    !preferences.pdfMode &&
                    !preferences.quality &&
                    !preferences.pdfQuality &&
                    !preferences.bitrate
                  ? "Compression is off. Click Compress or set a size limit."
                  : "No size savings at these settings.")}
          {doc.info?.sourceFormat === "webp" && !preferences.format && " Select PNG to convert this WebP."}
        </p>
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
            ? "Redacted · Image-only PDF"
            : doc.pdfEdits?.length
              ? result.pdfMode === "raster"
                ? "Edited · Image-only PDF"
                : "Edited PDF"
              : result.pdfMode === "raster"
                ? `Image-only · ${result.dpi} DPI · ${Math.round(result.quality! * 100)}% quality`
                : result.imagesOptimized
                  ? `${result.imagesOptimized} ${result.imagesOptimized === 1 ? "image" : "images"} optimized`
                  : "Lossless compression"}
        </p>
      ) : (
        <p>
          {formatLabel(format)} · {result.width} × {result.height} px ·{" "}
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
      {!result.original && result.pdfNote && <p>{result.pdfNote}</p>}
      {resizeNote && <p className="warning">{resizeNote}</p>}
      {(reducedDepth || (converted && doc.info?.hasProfile)) && (
        <p className="warning">
          {reducedDepth && `Converted from ${doc.info?.bitDepth}-bit to 8-bit. `}
          {doc.info?.hasProfile && "Converted to sRGB. The original color profile is omitted."}
        </p>
      )}
      {result.verdict === "artifacted" && (
        <p className="warning">Fine details may be lost. Check the magnifier before saving.</p>
      )}
    </div>
  );
}

function Filename({ doc, onRename }: { doc: Doc; onRename: (stem: string) => void }) {
  const [draft, setDraft] = useState<string>();
  const name = outputName(doc);
  const ext = "." + extFor(outputFormat(doc));
  const commit = () => {
    if (draft !== undefined) {
      onRename(draft.toLowerCase().endsWith(ext) ? draft.slice(0, -ext.length) : draft);
      setDraft(undefined);
    }
  };
  return draft === undefined ? (
    <button
      className="filename quiet"
      title="Rename output"
      aria-label={`Rename ${name}`}
      onClick={() => setDraft(name.slice(0, -ext.length))}
    >
      <span className="truncate">{name}</span>
      <Pencil size={14} />
    </button>
  ) : (
    <div className="rename">
      <input
        autoFocus
        aria-label="Output filename"
        value={draft}
        onFocus={(e) => e.target.select()}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") setDraft(undefined);
        }}
      />
      {ext}
      <button className="icon" aria-label="Confirm filename" onClick={commit}>
        <Check />
      </button>
    </div>
  );
}

function ArchiveButton({ doc }: { doc: Doc }) {
  const controller = useRef<AbortController | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => () => controller.current?.abort(), []);

  async function saveZip() {
    if (!doc.result) return;
    const { signal } = (controller.current = new AbortController());
    setError("");
    setBusy(true);
    const name = outputName(doc);
    try {
      const zip = await zipFiles([{ blob: doc.result.blob, name }], signal, () => {});
      if (!signal.aborted) download(zip, safeName(name.replace(/\.[^.]+$/, ""), "zip"));
    } catch (err) {
      if (!signal.aborted) setError(err instanceof Error ? err.message : "Couldn't create the ZIP.");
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
  onCopy: () => void;
  onRemove: () => void;
}

export function Instrument({ doc, onChange, onSave, onCopy, onRename, multiple, onRemove }: Props) {
  return (
    <aside className="inspector">
      <div className="inspector-body">
        <ResultSummary doc={doc} />
        {doc.error && !doc.info ? (
          <div className="actions">
            <button className="secondary" onClick={onRemove}>
              Remove file
            </button>
          </div>
        ) : (
          <Controls
            preferences={doc.preferences}
            doc={doc}
            onChange={onChange}
            onReset={() => onChange()}
            video={doc.kind === "video"}
            audio={doc.kind === "audio"}
            images={doc.kind === "image"}
            pdfs={doc.kind === "pdf"}
            dirty={doc.pinned}
          />
        )}
        {multiple && doc.pinned && <p className="pin-note">Custom settings. Reset to follow the batch.</p>}
      </div>
      <div className="actions">
        {doc.info && (
          <div className="line output-name">
            <Filename doc={doc} onRename={onRename} />
            <ArchiveButton key={doc.revision} doc={doc} />
          </div>
        )}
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
            <button
              className="secondary"
              title="Copy output image as PNG"
              onClick={onCopy}
              disabled={!doc.result || !!doc.result.blockedReason}
            >
              <Copy />
              Copy
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
