import { useEffect, useRef, useState } from "react";
import { Archive, AudioLines, Check, Film, ChevronRight, Download, File, PinOff, X } from "lucide-react";
import { outputFormat, outputName, sourceLabel } from "../lib/conversion";
import { download, zipFiles } from "../lib/export";
import { haptic } from "../lib/haptics";
import { timecode } from "../lib/audio-edits";
import { bytes, change, formatLabel } from "../lib/format";
import type { Doc, Preferences } from "../lib/types";
import { Controls } from "./Controls";
import { FormatChange } from "./FormatChange";

function sourceDetails(info: NonNullable<Doc["info"]>) {
  if (info.video) return timecode(info.video.duration, 1);
  if (info.audio) return timecode(info.audio.length / info.audio.sampleRate, 1);
  if (info.pages) return `${info.pages} ${info.pages === 1 ? "page" : "pages"}`;
  return `${info.width} × ${info.height}`;
}

interface Props {
  docs: Doc[];
  baseline: Preferences;
  updateAll: (preferences: Preferences, includePinned?: boolean) => void;
  onUpdate: (id: string, preferences?: Preferences) => void;
  onSelect: (id: string) => void;
  onSave: (doc: Doc) => void;
  onRemove: (id: string) => void;
  onClear: () => void;
}

export function Batch({ docs, baseline, updateAll, onSelect, onSave, onRemove, onClear, onUpdate }: Props) {
  const [archive, setArchive] = useState<{ version: string; count?: number; done?: boolean; error?: string }>();
  const [clearing, setClearing] = useState(false);
  const version = docs.map((d) => d.id + "." + d.revision).join(",");
  const { count, done, error } = archive?.version === version ? archive : {};
  const confirm = clearing && docs.length > 0;
  const abort = useRef<AbortController | null>(null);
  const savedTimer = useRef<number>(0);
  const ready = docs.filter((d) => d.result && !d.result.blockedReason);
  const pending = docs.filter((d) => !d.result && !d.error).length;
  const pinned = docs.filter((d) => d.pinned).length;
  const input = ready.reduce((n, d) => n + d.file.size, 0);
  const output = ready.reduce((n, d) => n + d.result!.blob.size, 0);
  const unchanged = ready.filter((d) => d.result?.original).length;
  const failed = docs.length - ready.length - pending;
  useEffect(() => {
    return () => {
      abort.current?.abort();
      window.clearTimeout(savedTimer.current);
    };
  }, [version]);

  async function saveAll() {
    haptic.tap();
    const controller = new AbortController();
    abort.current = controller;
    window.clearTimeout(savedTimer.current);
    setArchive({ version, count: 0 });
    try {
      const entries = ready.map((doc) => ({ name: outputName(doc), blob: doc.result!.blob }));
      const zip = await zipFiles(entries, controller.signal, (n) => setArchive({ version, count: n }));
      if (!controller.signal.aborted) {
        download(zip, "filesmith.zip");
        haptic.success();
        setArchive({ version, done: true });
        savedTimer.current = window.setTimeout(
          () => setArchive((prev) => (prev?.version === version && prev.done ? undefined : prev)),
          1400,
        );
      }
    } catch (err) {
      if (!controller.signal.aborted) {
        haptic.warning();
        setArchive({
          version,
          error: err instanceof Error ? err.message : "Couldn't create archive. Download files individually.",
        });
      }
    } finally {
      if (controller.signal.aborted && abort.current === controller) {
        setArchive((prev) => (prev?.version === version && prev.count !== undefined ? undefined : prev));
      }
    }
  }

  return (
    <main className="workspace batch">
      <section className="list">
        <div className="line list-heading">
          <h1>{docs.length} files</h1>
          {confirm ? (
            <div className="line">
              <button
                className="quiet"
                onClick={() => {
                  haptic.tap();
                  setClearing(false);
                }}
              >
                Cancel
              </button>
              <button
                className="secondary bad"
                onClick={() => {
                  haptic.tap();
                  onClear();
                }}
              >
                Remove all files
              </button>
            </div>
          ) : (
            <button
              className="quiet"
              onClick={() => {
                haptic.tap();
                setClearing(true);
              }}
            >
              Clear all
            </button>
          )}
        </div>
        <div className="file-row columns">
          <span>File</span>
          <span>Size</span>
          <span>Result</span>
        </div>
        {docs.map((d) => {
          const outSize = d.result ? (d.result.blockedBytes ?? d.result.blob.size) : 0;
          const blocked = d.error || d.result?.blockedReason;
          return (
            <div key={d.id} className="file-row">
              <div className="batch-file">
                <button
                  className="file-info"
                  onClick={() => {
                    haptic.tap();
                    onSelect(d.id);
                  }}
                  title={`Edit ${d.file.name}`}
                >
                  {d.kind === "video" ? (
                    <Film className="audio-tile" size={22} />
                  ) : d.kind === "audio" ? (
                    <AudioLines className="audio-tile" size={22} />
                  ) : d.info ? (
                    <img alt="" src={d.info.thumb} />
                  ) : (
                    <File size={20} />
                  )}
                  <span>
                    <strong className="truncate">{d.file.name}</strong>
                    {blocked ? (
                      <small className="bad">{blocked}</small>
                    ) : (
                      <small>
                        {d.result
                          ? d.result.original
                            ? sourceLabel(d)
                            : formatLabel(outputFormat(d))
                          : d.progress || "Waiting…"}
                        {d.result && <span className="mobile-bytes"> · {bytes(outSize)}</span>}
                        {d.result?.original && d.info && (
                          <span className="row-dim">
                            {" · "}
                            {sourceDetails(d.info)}
                          </span>
                        )}
                        {d.result && !d.result.original && (
                          <span className="row-dim">
                            {" "}
                            ·{" "}
                            {d.result.audio
                              ? timecode(d.result.audio.duration, 1)
                              : d.kind === "image" || d.kind === "video"
                                ? `${d.result.width} × ${d.result.height}`
                                : d.pdfEdits?.length
                                  ? d.pdfEdits.some((e) => e.type === "redact")
                                    ? "Redacted"
                                    : "Edited"
                                  : d.result.pdfMode === "raster"
                                    ? "Image-only"
                                    : d.result.imagesOptimized
                                      ? "Optimized"
                                      : "Lossless"}
                          </span>
                        )}
                        {d.result?.detailWarning && <span className="warning"> · Detail loss</span>}
                        {d.result?.resizeReason && <span className="warning"> · Resized</span>}
                        {d.pinned && " · Custom"}
                      </small>
                    )}
                  </span>
                  <ChevronRight size={14} />
                </button>
                <FormatChange doc={d} onChange={(prefs) => onUpdate(d.id, prefs)} />
              </div>
              <span className="row-size">
                {d.result && (outSize < d.file.size || d.result.blockedReason) && (
                  <span>{bytes(d.file.size)} → </span>
                )}
                {d.result ? bytes(outSize) : "—"}
              </span>
              <span
                className={d.result?.blockedReason ? "bad" : d.result && outSize < d.file.size ? "good" : ""}
              >
                {!d.result
                  ? "—"
                  : d.result.blockedReason
                    ? outSize < d.file.size
                      ? change(d.file.size, outSize)
                      : "Over limit"
                    : d.result.original
                      ? "Unchanged"
                      : outSize < d.file.size
                        ? change(d.file.size, outSize)
                        : d.pdfEdits?.length || d.timeline?.past.length
                          ? "Edited"
                          : d.kind !== "pdf" &&
                              outputFormat(d) !==
                                (d.info?.video?.format ?? d.info?.audio?.format ?? d.info?.sourceFormat)
                            ? "Converted"
                            : "Re-encoded"}
              </span>
              <div className="row-actions">
                {d.pinned && (
                  <button
                    className="icon"
                    aria-label={`Reset ${d.file.name} to batch settings`}
                    title="Use batch settings"
                    onClick={() => {
                      haptic.tap();
                      onUpdate(d.id);
                    }}
                  >
                    <PinOff />
                  </button>
                )}
                <button
                  className="icon"
                  disabled={!d.result || !!d.result.blockedReason}
                  title={`Download ${d.file.name}`}
                  aria-label={`Download ${d.file.name}`}
                  onClick={() => onSave(d)}
                >
                  <Download />
                </button>
                <button
                  className="icon"
                  title="Remove file"
                  aria-label={`Remove ${d.file.name}`}
                  onClick={() => {
                    haptic.tap();
                    onRemove(d.id);
                  }}
                >
                  <X />
                </button>
              </div>
            </div>
          );
        })}
      </section>
      <aside className="inspector">
        <div className="inspector-body">
          <Controls
            batchMax={docs.reduce((max, d) => Math.max(max, d.file.size), 0)}
            preferences={baseline}
            onChange={updateAll}
            onReset={() => updateAll({})}
            video={docs.some((d) => d.kind === "video")}
            audio={docs.some((d) => d.kind === "audio")}
            images={docs.some((d) => d.kind === "image")}
            pdfs={docs.some((d) => d.kind === "pdf")}
            dirty={Object.keys(baseline).length > 0}
          />
          {pinned > 0 && (
            <div className="pin-note">
              {pinned} {pinned === 1 ? "file has" : "files have"} custom settings.
              <button
                className="quiet"
                onClick={() => {
                  haptic.tap();
                  updateAll(baseline, true);
                }}
              >
                Apply batch settings to all
              </button>
            </div>
          )}
        </div>
        <div className="result" role="status">
          <div className="line">
            <h2>
              {ready.length} of {docs.length} ready
            </h2>
            {!!failed && <span className="warning">{failed} excluded</span>}
          </div>
          {!!pending && (
            <div className="size-meter">
              <i style={{ transform: `scaleX(${(docs.length - pending) / Math.max(1, docs.length)})` }} />
            </div>
          )}
          {input > 0 && (
            <p>
              {output < input
                ? `${bytes(input)} → ${bytes(output)} · ${change(input, output)}`
                : `${bytes(output)} total`}
              {unchanged > 0 && ` · ${unchanged} unchanged`}
            </p>
          )}
        </div>
        <div className="actions">
          {ready.some((d) => d.result?.pdfMode === "raster") && (
            <p className="warning">Rasterized PDFs lose text selection, forms and links.</p>
          )}
          {error && (
            <p role="alert" className="bad">
              {error}
            </p>
          )}
          {failed > 0 && <p className="warning">Files with errors are excluded from the ZIP.</p>}
          <div className="dock-summary" aria-hidden="true">
            <span>
              {ready.length}/{docs.length} files
              {!!failed && <span className="warning"> · {failed} excluded</span>}
            </span>
            {input > 0 &&
              (output < input ? (
                <span>
                  {bytes(input)} → <strong>{bytes(output)}</strong> ·{" "}
                  <span className="good">{change(input, output)}</span>
                </span>
              ) : (
                <span>
                  <strong>{bytes(output)}</strong> total
                </span>
              ))}
          </div>
          {count === undefined ? (
            <button
              className={ready.length > 0 && unchanged === ready.length ? "secondary" : "primary"}
              aria-label={done ? `Download ZIP (${ready.length})` : undefined}
              data-saved={done || undefined}
              disabled={!ready.length || !!pending}
              onClick={saveAll}
            >
              {done ? <Check /> : <Archive />}
              {pending
                ? `Processing ${pending} more…`
                : done
                  ? "ZIP saved"
                  : `Download ZIP (${ready.length})`}
            </button>
          ) : (
            <button
              className="secondary"
              onClick={() => {
                haptic.tap();
                abort.current?.abort();
                setArchive(undefined);
              }}
            >
              <span
                className="fill"
                aria-hidden="true"
                style={{ transform: `scaleX(${ready.length ? count / ready.length : 0})` }}
              />
              Cancel ZIP · {count} of {ready.length}
            </button>
          )}
        </div>
      </aside>
    </main>
  );
}
