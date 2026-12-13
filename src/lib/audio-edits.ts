// Clip boundaries are sample offsets into the immutable, decoded source.
// Edits only store ranges, so undo and duplication never copy PCM.
export interface Clip {
  start: number;
  end: number;
}
export interface Timeline {
  clips: Clip[];
  past: Clip[][];
  future: Clip[][];
}
export const frames = (clips: Clip[]) => clips.reduce((n, c) => n + c.end - c.start, 0);

export function sliceClips(clips: Clip[], start: number, end: number) {
  let position = 0;
  const result: Clip[] = [];
  for (const clip of clips) {
    const from = Math.max(0, start - position);
    const to = Math.min(clip.end - clip.start, end - position);
    if (to > from) result.push({ start: clip.start + from, end: clip.start + to });
    position += clip.end - clip.start;
    if (position >= end) break;
  }
  return result;
}

export function editTimeline(track: Timeline, edit: Clip[] | "undo" | "redo"): Timeline {
  const { past, clips, future } = track;
  if (edit === "undo")
    return past.length ? { past: past.slice(0, -1), clips: past.at(-1)!, future: [clips, ...future] } : track;
  if (edit === "redo")
    return future.length ? { past: [...past, clips], clips: future[0], future: future.slice(1) } : track;
  if (
    !edit.length ||
    (edit.every((c, i) => c.start === clips[i]?.start && c.end === clips[i]?.end) &&
      clips.length === edit.length)
  )
    return track;
  return { past: [...past.slice(-49), clips], clips: edit, future: [] };
}

export function timecode(seconds: number, digits = 3) {
  const ticks = Math.round(seconds * 10 ** digits);
  const whole = Math.floor(ticks / 10 ** digits);
  return (
    Math.floor(whole / 60) +
    ":" +
    String(whole % 60).padStart(2, "0") +
    (digits ? "." + String(ticks % 10 ** digits).padStart(digits, "0") : "")
  );
}

export function parseTime(text: string) {
  const match = /^(?:(\d+):)?(\d+(?:[.,]\d*)?|[.,]\d+)$/.exec(text.trim());
  if (!match) return NaN;
  return Number(match[1] ?? 0) * 60 + Number(match[2].replace(",", "."));
}
