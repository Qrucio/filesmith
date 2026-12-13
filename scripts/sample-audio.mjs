// Rebuild the short original demo loop with Node and ffmpeg.
import { execFileSync } from "node:child_process";
const rate = 44100;
const beat = 0.5;
const wave = (f, t) => Math.sin(2 * Math.PI * f * t);
const hz = (key) => 440 * 2 ** ((key - 69) / 12);
const samples = new Float32Array(rate * 12 * 2);
const pattern = [64, 71, 74, 78, 62, 69, 73, 76, 60, 67, 71, 74, 59, 66, 69, 74];
for (let n = 0; n < 48; n++) {
  const note = pattern[n % 16] + (n >= 32 ? 12 : 0);
  const root = pattern[Math.floor((n % 16) / 4) * 4] - 24;
  for (let i = 0; i < rate * 1.6; i++) {
    const index = (n * rate * beat) / 2 + i;
    if (index >= samples.length / 2) break;
    const t = i / rate;
    const f = hz(note);
    const bell =
      (wave(f, t) + 0.18 * wave(f * 2.003, t) + 0.07 * wave(f * 3.99, t)) *
      Math.exp(-t * 6) *
      Math.min(1, t * 250);
    const bass = n % 4 === 0 ? wave(hz(root), t) * Math.exp(-t * 3) * Math.min(t * 55, 1) : 0;
    const pulse = n >= 16 && n % 2 === 0 ? wave(56, t + 0.05 * (1 - Math.exp(-t * 40))) * Math.exp(-t * 18) : 0;
    const fade = Math.min(1, (12 - index / rate) * 3);
    for (let ch = 0; ch < 2; ch++) {
      samples[index * 2 + ch] += fade * (0.34 * bass + 0.34 * pulse + bell * (n % 2 === ch ? 0.34 : 0.22));
    }
  }
}
execFileSync(
  "ffmpeg",
  [
    "-loglevel",
    "error",
    "-y",
    "-f",
    "f32le",
    "-ar",
    String(rate),
    "-ac",
    "2",
    "-i",
    "-",
    "-sample_fmt",
    "s16",
    "public/samples/afterglow.flac",
  ],
  { input: Buffer.from(samples.buffer) },
);
