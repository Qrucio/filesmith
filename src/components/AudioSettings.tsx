import {
  audioOutputFormat,
  defaultBitrate,
  lossyRates,
  maxBitrate,
  sampleRates,
  selectableBitrates,
} from "../lib/audio-settings";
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
  const max = maxBitrate(format, mono);
  const allowedBitrates = selectableBitrates.filter((b) => b <= max);
  const rate = prefs.bitrate ? Math.min(max, prefs.bitrate) : undefined;
  const standard = defaultBitrate(mono);
  const bitrateIndex = Math.max(0, allowedBitrates.indexOf(rate ?? standard));
  const fadeMax = Math.min(10, Math.floor(duration * 5) / 10);
  const fadeIn = Math.min(prefs.fadeIn ?? 0, fadeMax);
  const fadeOut = Math.min(prefs.fadeOut ?? 0, fadeMax);
  const outFormat = audioOutputFormat(prefs, track?.format);
  const sourceRate = track?.sourceSampleRate ?? track?.sampleRate;
  const hasEdits =
    !!(prefs.mono || prefs.gainDb || prefs.fadeIn || prefs.fadeOut) ||
    (!!prefs.sampleRate && prefs.sampleRate !== sourceRate) ||
    !!(
      track &&
      doc?.timeline &&
      (doc.timeline.clips.length !== 1 ||
        doc.timeline.clips[0].start !== 0 ||
        doc.timeline.clips[0].end !== track.length)
    );
  const autoLabel =
    !hasEdits && (doc?.result?.original || !compress)
      ? "Original"
      : `Auto · ${outFormat.toUpperCase()}`;
  let maxPeak = 0;
  if (track?.peaks.length) {
    const activeClips = (doc?.timeline ?? track.initial).clips;
    const { peaks, length } = track;
    for (const clip of activeClips) {
      const first = Math.max(0, Math.floor((clip.start * peaks.length) / length));
      const last = Math.min(peaks.length, Math.ceil((clip.end * peaks.length) / length));
      for (let i = first; i < last; i++) {
        if (peaks[i] > maxPeak) maxPeak = peaks[i];
      }
    }
  }
  const peakDb = maxPeak > 0 ? 20 * Math.log10(maxPeak) : -Infinity;
  const currentGain = prefs.gainDb ?? 0;
  const willClip = Number.isFinite(peakDb) && peakDb + currentGain > 0.05;
  const normalizeDb = Number.isFinite(peakDb)
    ? Math.max(-24, Math.min(12, Math.round((-1 - peakDb) * 2) / 2))
    : undefined;
  const canNormalize = normalizeDb !== undefined && Math.abs(normalizeDb - currentGain) >= 0.5;
  const estBitrate = prefs.ceiling && duration > 0 ? (prefs.ceiling * 8) / (1000 * duration) : Infinity;
  const measuredRate = doc?.result?.audio?.bitrate;
  const suggestMono =
    !mono &&
    lossy &&
    !!prefs.ceiling &&
    !doc?.result?.original &&
    (!!doc?.result?.blockedReason ||
      (measuredRate !== undefined ? measuredRate <= 64 : estBitrate <= 64));
  const extras = [
    prefs.mono && "Mono",
    prefs.gainDb && `${prefs.gainDb > 0 ? "+" : ""}${prefs.gainDb} dB`,
    fadeIn && `${fadeIn}s in`,
    fadeOut && `${fadeOut}s out`,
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
              ? autoLabel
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
                  sampleRate: f === "wav" || f === "flac" || lossyRates.includes(prefs.sampleRate ?? 0)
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
                <option value="">Automatic · {standard} kbps</option>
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
      {suggestMono && (
        <div className="format-change">
          <span className="warning">Tight limit — mono doubles headroom per channel.</span>
          <button
            type="button"
            className="quiet"
            onClick={() => {
              haptic.tap();
              set({ mono: true });
            }}
          >
            Mix to mono
          </button>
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
            {(lossy ? lossyRates : sampleRates).map((n) => (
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
            const min = gain ? -24 : 0;
            const maxValue = gain ? 12 : fadeMax;
            const value = Math.min(prefs[key] ?? 0, maxValue);
            return (
              <div className="control" key={key}>
                <div className="line">
                  <label htmlFor={key}>
                    {{ gainDb: "Volume", fadeIn: "Fade in", fadeOut: "Fade out" }[key]}
                  </label>
                  <span className="audio-gain-readout">
                    {gain && normalizeDb !== undefined && (
                      <button
                        type="button"
                        className="quiet audio-inline-action"
                        disabled={!canNormalize}
                        title={`Set volume to ${normalizeDb > 0 ? "+" : ""}${normalizeDb} dB (peak −1 dBFS)`}
                        onClick={() => {
                          haptic.tap();
                          set({ gainDb: normalizeDb });
                        }}
                      >
                        Normalize
                      </button>
                    )}
                    <output htmlFor={key}>
                      {gain && value > 0 ? "+" : ""}
                      {Number(value.toFixed(2))}
                      {gain ? " dB" : " s"}
                    </output>
                  </span>
                </div>
                <input
                  type="range"
                  id={key}
                  min={min}
                  max={maxValue}
                  step={gain ? 0.5 : 0.1}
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
          {willClip && (
            <p className="warning">
              Peaks reach +{(peakDb + currentGain).toFixed(1)} dBFS and may clip.
            </p>
          )}
        </div>
      </details>
    </>
  );
}
