import { frames } from "../lib/audio-edits";
import { haptic } from "../lib/haptics";
import { ChevronDown } from "lucide-react";
import type { Doc, Preferences } from "../lib/types";

export function AudioSettings({
  doc,
  prefs,
  set,
  compress,
}: {
  doc?: Doc;
  prefs: Preferences;
  set: (prefs: Preferences) => void;
  compress: boolean;
}) {
  const format = prefs.audioFormat ?? "auto";
  const lossy = format !== "wav" && format !== "flac";
  const mono = prefs.mono || doc?.info?.audio?.channels === 1;
  const track = doc?.info?.audio;
  const duration = track ? frames((doc?.timeline ?? track.initial).clips) / track.sampleRate : 20;
  const max = format === "m4a" ? (mono ? 192 : 256) : 320;
  const allowedBitrates = [32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320].filter((b) => b <= max);
  const rate = prefs.bitrate ? Math.min(max, prefs.bitrate) : undefined;
  const defaultBitrate = mono ? 96 : 160;
  const bitrateIndex = Math.max(0, allowedBitrates.indexOf(rate ?? defaultBitrate));
  const sampleRates = lossy
    ? [32000, 44100, 48000]
    : [16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000];
  const extras = [
    prefs.mono && "Mono",
    prefs.gainDb && `${prefs.gainDb > 0 ? "+" : ""}${prefs.gainDb} dB`,
    prefs.fadeIn && `${prefs.fadeIn}s in`,
    prefs.fadeOut && `${prefs.fadeOut}s out`,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <>
      <div className="control">
        <div className="line">
          Audio format
          <small>
            {format === "auto"
              ? compress
                ? doc?.result?.original
                  ? "Original"
                  : "Auto · MP3"
                : "Original"
              : { mp3: "Compatible", m4a: "AAC", flac: "Lossless codec", wav: "PCM · 16-bit" }[format]}
          </small>
        </div>
        <div className="options formats" role="group" aria-label="Audio format">
          {(["auto", "mp3", "m4a", "flac", "wav"] as const).map((f) => (
            <button
              key={f}
              aria-pressed={format === f}
              onClick={() => {
                if (format !== f) haptic.tap();
                set({
                  audioFormat: f === "auto" ? undefined : f,
                  bitrate: undefined,
                  sampleRate: f === "wav" || f === "flac" || [32000, 44100, 48000].includes(prefs.sampleRate ?? 0)
                    ? prefs.sampleRate
                    : undefined,
                });
              }}
            >
              {f === "auto" ? "Auto" : f.toUpperCase()}
            </button>
          ))}
        </div>
      </div>
      {lossy && !prefs.ceiling && (
        <div className="control">
          <div className="line">
            <label htmlFor="bitrate">Bitrate (kbps)</label>
            <div className="select">
              <select
                id="bitrate"
                value={rate ?? ""}
                onChange={(e) => {
                  haptic.tap();
                  set({ bitrate: Number(e.target.value) || undefined });
                }}
              >
                <option value="">Automatic · {defaultBitrate} kbps</option>
                {allowedBitrates.map((b) => (
                  <option key={b} value={b}>
                    {b} kbps
                  </option>
                ))}
              </select>
              <ChevronDown />
            </div>
          </div>
          <input
            type="range"
            aria-label="Bitrate slider"
            min={0}
            max={allowedBitrates.length - 1}
            step={1}
            value={bitrateIndex}
            style={{
              backgroundSize: (bitrateIndex / Math.max(1, allowedBitrates.length - 1)) * 100 + "% 100%",
            }}
            onChange={(e) => {
              const idx = Number(e.target.value);
              if (idx === 0 || idx === allowedBitrates.length - 1) haptic.snap();
              else haptic.tick();
              set({ bitrate: allowedBitrates[idx] });
            }}
          />
        </div>
      )}
      <div className="line">
        <label htmlFor="rate">Sample rate (kHz)</label>
        <div className="select">
          <select
            id="rate"
            value={prefs.sampleRate ?? ""}
            onChange={(e) => {
              haptic.tap();
              set({ sampleRate: Number(e.target.value) || undefined });
            }}
          >
            <option value="">Automatic</option>
            {sampleRates.map((n) => (
              <option key={n} value={n}>
                {n / 1000} kHz
              </option>
            ))}
          </select>
          <ChevronDown />
        </div>
      </div>
      <details className="settings-group">
        <summary className="line" onClick={() => haptic.tap()}>
          <span>Audio settings</span>
          <span>
            {extras}
            <ChevronDown size={16} />
          </span>
        </summary>
        <div className="settings-fields">
          <label className="mono-check">
            <input
              type="checkbox"
              checked={!!mono}
              disabled={track?.channels === 1}
              onChange={(e) => {
                haptic.tap();
                set({ mono: e.target.checked || undefined });
              }}
            />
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
                  onChange={(e) => {
                    const val = Number(e.target.value);
                    if (val === min || val === maxValue || (gain && val === 0)) haptic.snap();
                    else if (gain ? val % 6 === 0 : Math.round(val * 10) % 10 === 0) haptic.tick();
                    set({ [key]: val });
                  }}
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
