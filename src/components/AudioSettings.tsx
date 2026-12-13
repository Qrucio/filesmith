import { frames } from "../lib/audio-edits";
import { ChevronDown } from "lucide-react";
import type { Doc, Preferences } from "../lib/types";

export function AudioSettings({
  doc,
  prefs,
  set,
}: {
  doc?: Doc;
  prefs: Preferences;
  set: (prefs: Preferences) => void;
}) {
  const format = prefs.audioFormat ?? "auto";
  const lossy = format !== "wav" && format !== "flac";
  const mono = prefs.mono || doc?.info?.audio?.channels === 1;
  const track = doc?.info?.audio;
  const duration = track ? frames((doc?.timeline ?? track.initial).clips) / track.sampleRate : 20;
  const max = format === "m4a" ? (mono ? 192 : 256) : 320;
  const rate = prefs.bitrate ? Math.min(max, prefs.bitrate) : undefined;
  return (
    <>
      <div className="control">
        <div className="line">
          Audio format
          <small>
            {format === "auto"
              ? doc?.result?.original
                ? "Original"
                : "Auto · MP3"
              : { mp3: "Compatible", m4a: "AAC", flac: "Lossless codec", wav: "PCM · 16-bit" }[format]}
          </small>
        </div>
        <div className="options formats" role="group" aria-label="Audio format">
          {(["auto", "mp3", "m4a", "flac", "wav"] as const).map((f) => (
            <button
              key={f}
              aria-pressed={format === f}
              onClick={() => set({ audioFormat: f === "auto" ? undefined : f, bitrate: undefined })}
            >
              {f === "auto" ? "Auto" : f.toUpperCase()}
            </button>
          ))}
        </div>
      </div>
      {lossy && !prefs.ceiling && (
        <div className="line">
          <label htmlFor="bitrate">Bitrate</label>
          <div className="select">
            <select
              id="bitrate"
              value={rate ?? ""}
              onChange={(e) => set({ bitrate: Number(e.target.value) || undefined })}
            >
              <option value="">Automatic</option>
              {[32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320]
                .filter((b) => b <= max)
                .map((b) => (
                  <option key={b} value={b}>
                    {b} kbps
                  </option>
                ))}
            </select>
            <ChevronDown />
          </div>
        </div>
      )}
      <details className="pdf-advanced">
        <summary className="line">
          <span>Audio settings</span>
          <span>
            {prefs.mono ? "Mono" : ""}
            <ChevronDown size={16} />
          </span>
        </summary>
        <div className="pdf-options">
          <div className="line">
            <label htmlFor="rate">Sample rate</label>
            <div className="select">
              <select
                id="rate"
                value={prefs.sampleRate ?? ""}
                onChange={(e) => set({ sampleRate: Number(e.target.value) || undefined })}
              >
                <option value="">Automatic</option>
                {[32000, 44100, 48000].map((n) => (
                  <option key={n} value={n}>
                    {n / 1000} kHz
                  </option>
                ))}
              </select>
              <ChevronDown />
            </div>
          </div>
          <label className="mono-check">
            <input type="checkbox" checked={!!prefs.mono} onChange={(e) => set({ mono: e.target.checked })} />
            Mix down to mono
          </label>
          {(["gainDb", "fadeIn", "fadeOut"] as const).map((key) => {
            const gain = key === "gainDb";
            const value = Math.min(prefs[key] ?? 0, gain ? 12 : duration / 2);
            const min = gain ? -24 : 0;
            const maxValue = gain ? 12 : Math.min(10, Math.floor(duration * 5) / 10);
            return (
              <div className="control" key={key}>
                <div className="line">
                  <label htmlFor={key}>
                    {{ gainDb: "Volume", fadeIn: "Fade in", fadeOut: "Fade out" }[key]}
                  </label>
                  <output htmlFor={key}>
                    {gain && value > 0 ? "+" : ""}
                    {Number(value.toFixed(2))}
                    {gain ? " dB" : " s"}
                  </output>
                </div>
                <input
                  type="range"
                  id={key}
                  min={min}
                  max={maxValue}
                  step={gain ? 1 : 0.1}
                  value={value}
                  style={{
                    backgroundSize: Math.min(100, (100 * (value - min)) / (maxValue - min || 1)) + "% 100%",
                  }}
                  onChange={(e) => set({ [key]: Number(e.target.value) })}
                />
              </div>
            );
          })}
          {(prefs.gainDb ?? 0) > 0 && <p className="warning">Boosting loud recordings can cause distortion.</p>}
        </div>
      </details>
    </>
  );
}
