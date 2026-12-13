import { useRef, useState } from "react";
import { Bookmark, Trash2, X } from "lucide-react";
import { bytes, formatLabel } from "../lib/format";
import type { Preferences } from "../lib/types";

const key = "filesmith.presets.v1";
type Preset = { name: string; settings: Preferences };

function valid({ name, settings: s }: Preset) {
  return (
    typeof name === "string" &&
    s &&
    (s.compress === undefined || typeof s.compress === "boolean") &&
    (!s.audioFormat || ["mp3", "m4a", "wav", "flac"].includes(s.audioFormat)) &&
    (s.bitrate === undefined || [32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320].includes(s.bitrate)) &&
    (s.sampleRate === undefined ||
      [16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000].includes(s.sampleRate)) &&
    (s.mono === undefined || typeof s.mono === "boolean") &&
    (s.gainDb === undefined || (Number.isFinite(s.gainDb) && s.gainDb >= -24 && s.gainDb <= 12)) &&
    [s.fadeIn, s.fadeOut].every((v) => v === undefined || (Number.isFinite(v) && v >= 0 && v <= 10)) &&
    (!s.format || ["jpeg", "webp", "png", "avif"].includes(s.format)) &&
    (s.pdfMode === undefined || ["smart", "lossless", "raster"].includes(s.pdfMode)) &&
    (s.dpi === undefined || [72, 96, 120, 150, 200, 300].includes(s.dpi)) &&
    (s.quality === undefined || (Number.isFinite(s.quality) && s.quality >= 0.05 && s.quality <= 1)) &&
    (s.pdfQuality === undefined ||
      (Number.isFinite(s.pdfQuality) && s.pdfQuality >= 0.05 && s.pdfQuality <= 1)) &&
    [s.ceiling, s.maxEdge].every((n) => n == null || (Number.isSafeInteger(n) && n > 0))
  );
}

function read(): Preset[] {
  try {
    return JSON.parse(localStorage.getItem(key) || "[]")
      .filter(valid)
      .map((preset: Preset) => {
        const s = preset.settings;
        if (s.pdfQuality === undefined && (s.dpi || s.pdfMode) && !s.format) s.pdfQuality = s.quality;
        return preset;
      });
  } catch {
    return [];
  }
}

function describe(s: Preferences) {
  return (
    [
      s.compress && !s.ceiling && "Compress",
      s.ceiling && bytes(s.ceiling),
      s.format && formatLabel(s.format),
      s.audioFormat && formatLabel(s.audioFormat),
      s.bitrate && !s.ceiling && s.bitrate + " kbps",
      s.mono && "Mono",
      s.sampleRate && s.sampleRate / 1000 + " kHz",
      s.gainDb && s.gainDb + " dB",
      s.fadeIn && s.fadeIn + "s fade in",
      s.fadeOut && s.fadeOut + "s fade out",
      s.maxEdge && `${s.maxEdge} px`,
      s.pdfMode && { smart: "Automatic PDF", lossless: "Lossless PDF", raster: "Rasterize PDF" }[s.pdfMode],
      s.pdfMode !== "lossless" && s.dpi && `${s.dpi} DPI`,
      !s.ceiling && s.quality && `${Math.round(s.quality * 100)}% quality`,
      !s.ceiling && s.pdfQuality && `${Math.round(s.pdfQuality * 100)}% PDF quality`,
      s.ceiling && s.keepDimensions && "Fixed resolution",
      s.reencode && "Re-encode",
    ]
      .filter(Boolean)
      .join(" · ") || "Automatic settings"
  );
}

export function Presets({ settings, apply }: { settings: Preferences; apply: (next: Preferences) => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [items, setItems] = useState<Preset[]>([]);
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const existing = items.find((item) => item.name === name.trim());

  function write(next: Preset[]) {
    try {
      localStorage.setItem(key, JSON.stringify(next));
      setItems(next);
      setName("");
      setError("");
    } catch {
      setError("Couldn't save presets. Enable site storage and try again.");
    }
  }

  return (
    <>
      <button
        className="quiet"
        onClick={() => {
          setItems(read());
          setError("");
          setName("");
          dialog.current?.showModal();
        }}
      >
        <Bookmark size={14} />
        Presets
      </button>
      <dialog
        ref={dialog}
        aria-label="Presets"
        onClick={(e) => {
          if (e.target === dialog.current) dialog.current.close();
        }}
      >
        <div className="presets">
          <div className="line">
            <h2>Presets</h2>
            <button className="icon" title="Close presets" onClick={() => dialog.current?.close()}>
              <X />
            </button>
          </div>
          {items.map((item) => (
            <div className="line saved" key={item.name}>
              <button
                onClick={() => {
                  apply(item.settings);
                  dialog.current?.close();
                }}
              >
                <strong>{item.name}</strong>
                <small>{describe(item.settings)}</small>
              </button>
              <button
                className="icon"
                aria-label={`Delete ${item.name}`}
                onClick={() => write(items.filter((i) => i !== item))}
              >
                <Trash2 />
              </button>
            </div>
          ))}
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (name.trim()) write([...items.filter((i) => i !== existing), { name: name.trim(), settings }]);
            }}
          >
            <label htmlFor="preset">Save current settings on this device</label>
            <p>{describe(settings)}</p>
            <div className="line">
              <input
                id="preset"
                required
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="Preset name"
                maxLength={48}
              />
              <button className="primary" disabled={!name.trim()}>
                {existing ? "Replace" : "Save preset"}
              </button>
            </div>
            {error && (
              <p className="bad" role="alert">
                {error}
              </p>
            )}
          </form>
        </div>
      </dialog>
    </>
  );
}
