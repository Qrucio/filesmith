import { memo, useCallback, useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type CSSProperties, type PointerEvent } from "react";
import {
  ArrowLeft,
  ArrowLeftToLine,
  ArrowRight,
  ArrowRightToLine,
  AudioLines,
  CopyPlus,
  Crop,
  GripVertical,
  Headphones,
  LoaderCircle,
  Minus,
  Pause,
  Play,
  Plus,
  Redo2,
  Repeat,
  Scissors,
  SkipBack,
  SplitSquareHorizontal,
  Undo2,
} from "lucide-react";
import { decode, maxSamples, schedule } from "../lib/audio";
import {
  editTimeline,
  frames,
  parseTime,
  sliceClips,
  timecode,
  type Clip,
  type Timeline,
} from "../lib/audio-edits";
import type { AudioInfo, Doc } from "../lib/types";
import { formatLabel } from "../lib/format";
import { haptic } from "../lib/haptics";
import "../styles/audio.css";

type Props = { doc: Doc; onEdit: (timeline: Timeline) => void };
type Selection = { start: number; end: number };
export default function AudioEditor(props: Props) {
  const { info, error } = props.doc;
  if (!info?.audio)
    return <div className="stage">{error ? <AudioLines size={44} /> : <LoaderCircle className="spin" />}</div>;
  return <Editor {...props} audio={info.audio} />;
}

function TimeField({
  label,
  position,
  rate,
  change,
}: {
  label: string;
  position: number;
  rate: number;
  change: (frame: number) => void;
}) {
  const [draft, setDraft] = useState<string>();
  return (
    <label>
      {label}
      <input
        aria-label={"Selection " + label.toLowerCase()}
        value={draft ?? timecode(position / rate)}
        onFocus={(e) => e.target.select()}
        inputMode="decimal"
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") e.currentTarget.blur();
          if (e.key === "Escape") setDraft(undefined);
          if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            setDraft(undefined);
            change(position + Math.round(rate * (e.shiftKey ? 1 : 0.01)) * (e.key === "ArrowUp" ? 1 : -1));
          }
        }}
        onBlur={() => {
          if (draft === undefined) return;
          const value = parseTime(draft);
          if (Number.isFinite(value)) change(Math.round(value * rate));
          setDraft(undefined);
        }}
      />
    </label>
  );
}

const Wave = memo(function Wave({
  audio,
  clips,
  zoom,
  gainDb,
  fadeIn,
  fadeOut,
  previewOriginal,
}: {
  audio: AudioInfo;
  clips: Clip[];
  zoom: number;
  gainDb: number;
  fadeIn: number;
  fadeOut: number;
  previewOriginal: boolean;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const el = canvas.current!;
    function draw() {
      const w = el.clientWidth,
        h = el.clientHeight;
      if (!w || !h) return;
      const px = Math.min(devicePixelRatio, 2, 8192 / w);
      el.width = Math.round(w * px);
      el.height = Math.round(h * px);
      const ctx = el.getContext("2d")!;
      ctx.scale(px, px);
      const styles = getComputedStyle(el);
      const isLight = document.documentElement.dataset.theme === "light";
      const barColor = styles.getPropertyValue("--accent").trim() || "#ff8f2b";
      const clipColor = isLight
        ? styles.getPropertyValue("--bad").trim() || "#ba362c"
        : styles.getPropertyValue("--ember").trim() || "#e8382c";
      const count = frames(clips);
      const { peaks, length, sampleRate } = audio;
      const duration = count / sampleRate;
      const fIn = previewOriginal ? 0 : Math.min(fadeIn || 0, duration / 2);
      const fOut = previewOriginal ? 0 : Math.min(fadeOut || 0, duration / 2);
      const gain = previewOriginal ? 1 : 10 ** ((gainDb || 0) / 20);
      let activeColor = barColor;
      ctx.fillStyle = barColor;
      let offset = 0;
      const step = w > 3000 ? 2 : 3;
      for (const clip of clips) {
        const left = (w * offset) / count;
        offset += clip.end - clip.start;
        const right = (w * offset) / count;
        for (let x = left; x < right; x += step) {
          const first = Math.floor(((clip.start + ((x - left) * count) / w) * peaks.length) / length);
          const last = Math.ceil(
            (Math.min(clip.end, clip.start + ((x - left + step) * count) / w) * peaks.length) / length,
          );
          let peak = 0;
          for (let i = first; i < last; i++) peak = Math.max(peak, peaks[i] || 0);
          const barW = Math.min(step - 0.85, right - x);
          const t = ((x + barW * 0.5) / w) * duration;
          const env = Math.min(1, fIn > 0 ? t / fIn : 1, fOut > 0 ? (duration - t) / fOut : 1);
          const scaled = peak * gain * env;
          const nextColor = !previewOriginal && gain > 1 && scaled > 1 ? clipColor : barColor;
          if (nextColor !== activeColor) {
            ctx.fillStyle = nextColor;
            activeColor = nextColor;
          }
          const height = Math.max(2, Math.min(1, scaled) * h * 0.9);
          ctx.fillRect(x, (h - height) / 2, barW, height);
        }
      }
    }
    const observer = new ResizeObserver(draw);
    observer.observe(el);
    const themeObserver = new MutationObserver(draw);
    themeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    draw();
    return () => {
      observer.disconnect();
      themeObserver.disconnect();
    };
  }, [clips, audio, zoom, gainDb, fadeIn, fadeOut, previewOriginal]);
  return <canvas ref={canvas} aria-hidden="true" />;
});

function Editor({ doc, audio, onEdit }: Props & { audio: AudioInfo }) {
  const [previewOriginal, setPreviewOriginal] = useState(false);
  const edited = doc.timeline ?? audio.initial;
  const timeline = previewOriginal ? audio.initial : edited;
  if (previewOriginal && doc.result?.original) setPreviewOriginal(false);
  const { clips } = timeline;
  const total = frames(clips);
  const rate = audio.sampleRate;
  const [range, setRange] = useState<Selection>({ start: 0, end: 0 });
  const { start, end } = range;
  const chosen = end > start;
  const [cursor, setCursor] = useState(0);
  const [zoom, setZoom] = useState(1);
  const [playing, setPlaying] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [loop, setLoop] = useState(false);
  const [dropTarget, setDropTarget] = useState<number>();
  const output = !doc.result?.original && doc.result?.blob.size ? doc.result.blob : undefined;
  const [warning, setWarning] = useState("");
  const context = useRef<AudioContext | null>(null);
  const liveGain = useRef<GainNode | null>(null);
  const playbackGainBase = useRef(0);
  const playback = useRef<ReturnType<typeof schedule> | null>(null);
  const generation = useRef(0);
  const raf = useRef(0);
  const loopCache = useRef<{ key: string; buffer: AudioBuffer } | null>(null);
  const pendingZoomAnchor = useRef<{ frac: number; pointerX: number } | null>(null);

  const { mono, gainDb, fadeIn, fadeOut, sampleRate: prefSampleRate } = doc.preferences;

  const scroll = useRef<HTMLDivElement>(null);
  const dragSnap = useRef<number | null>(null);
  const drag = useRef<{ anchor: number; x: number; mode: "handle" | "select" | "scrub"; resume?: boolean } | null>(
    null,
  );
  const stop = useCallback(() => {
    generation.current++;
    cancelAnimationFrame(raf.current);
    playback.current?.stop();
    playback.current = null;
    setPreparing(false);
    setPlaying(false);
  }, []);
  useEffect(
    () => () => {
      stop();
      liveGain.current?.disconnect();
      liveGain.current = null;
      void context.current?.close();
    },
    [stop],
  );
  useEffect(() => () => stop(), [clips, mono, fadeIn, fadeOut, prefSampleRate, stop]);
  useEffect(() => {
    if (liveGain.current && context.current) {
      const delta = previewOriginal ? 0 : (gainDb ?? 0) - playbackGainBase.current;
      liveGain.current.gain.setTargetAtTime(10 ** (delta / 20), context.current.currentTime, 0.015);
    }
  }, [gainDb, previewOriginal]);
  useEffect(() => {
    loopCache.current = null;
  }, [doc.file, clips, mono, fadeIn, fadeOut, rate]);

  async function play(startAt?: number, loopState = loop) {
    if (preparing) return;
    if (playing && startAt === undefined) {
      stop();
      return;
    }
    const ticket = ++generation.current;
    setWarning("");
    setPreparing(true);
    try {
      const ctx = (context.current ??= new AudioContext());
      if (!liveGain.current) {
        const gainNode = ctx.createGain();
        gainNode.connect(ctx.destination);
        liveGain.current = gainNode;
      }
      await ctx.resume();
      const direct = previewOriginal ? doc.file : output;
      let buffer = await decode(direct ?? doc.file, rate);
      if (generation.current !== ticket) return;
      const pos = startAt ?? cursor;
      const scoped = chosen && (loopState || (pos >= start && pos < end));
      const from = scoped ? start : 0;
      const to = scoped ? end : total;
      const at = pos >= from && pos < to ? pos : from;
      const gainNode = liveGain.current;
      playbackGainBase.current = direct ? (previewOriginal ? 0 : (gainDb ?? 0)) : 0;
      const targetGain = previewOriginal || direct ? 1 : 10 ** ((gainDb ?? 0) / 20);
      gainNode.gain.setValueAtTime(targetGain, ctx.currentTime);
      const previewPrefs = { ...doc.preferences, gainDb: 0 };
      if (loopState || direct) {
        // Browser looping is sample-clock driven and continues in background tabs.
        if (!direct) {
          const cacheKey = JSON.stringify([clips, mono ?? false, fadeIn ?? 0, fadeOut ?? 0, rate]);
          if (loopCache.current?.key === cacheKey) {
            buffer = loopCache.current.buffer;
          } else {
            const mix = new OfflineAudioContext(mono ? 1 : audio.channels, total, rate);
            schedule(mix, buffer, clips, previewPrefs);
            buffer = await mix.startRendering();
            if (generation.current !== ticket) return;
            loopCache.current = { key: cacheKey, buffer };
          }
        }
        const source = ctx.createBufferSource();
        source.buffer = buffer;
        source.loop = loopState;
        source.loopStart = from / rate;
        source.loopEnd = to / rate;
        source.connect(gainNode);
        const clock = ctx.currentTime;
        if (loopState) source.start(clock, at / rate);
        else source.start(clock, at / rate, (to - at) / rate);
        playback.current = {
          start: clock,
          stop: () => {
            source.stop();
            source.disconnect();
          },
        };
      } else playback.current = schedule(ctx, buffer, clips, previewPrefs, at, to, gainNode);
      setPreparing(false);
      setPlaying(true);
      let lastTick = -Infinity;
      const tick = (frameTime: number) => {
        if (!playback.current || generation.current !== ticket) return;
        const now = at + Math.round((ctx.currentTime - playback.current.start) * rate);
        if (now >= to && !loopState) {
          stop();
          setCursor(from);
          return;
        }
        if (frameTime - lastTick >= 32) {
          setCursor(from + ((now - from) % (to - from)));
          lastTick = frameTime;
        }
        raf.current = requestAnimationFrame(tick);
      };
      tick(performance.now());
    } catch {
      if (generation.current === ticket) {
        stop();
        setWarning("Playback unavailable. Check the browser’s audio permissions.");
      }
    }
  }

  const resumePreview = useRef(false);
  const resume = useEffectEvent(() => void play(cursor));
  useEffect(() => {
    if (resumePreview.current) resume();
    resumePreview.current = false;
  }, [previewOriginal]);

  function togglePreview() {
    haptic.tap();
    // Match the same source sample across trims and rearranged clips.
    let offset = 0;
    let position = 0;
    for (const clip of edited.clips) {
      const length = clip.end - clip.start;
      if (previewOriginal ? cursor >= clip.start && cursor < clip.end : cursor < offset + length) {
        position = previewOriginal ? offset + cursor - clip.start : clip.start + cursor - offset;
        break;
      }
      offset += length;
    }
    resumePreview.current = playing;
    select(position);
    setPreviewOriginal(!previewOriginal);
  }

  function seek(frame: number, resume = playing) {
    stop();
    setCursor(frame);
    if (resume && (frame < total || loop)) void play(frame);
  }
  function select(a: number, b = a) {
    stop();
    setCursor(a);
    setRange({ start: a, end: b });
  }
  function commit(edit: Clip[] | "undo" | "redo", a = 0, b = a) {
    if (previewOriginal) return;
    const next = editTimeline(timeline, edit);
    if (next === timeline) return;
    if (next.clips.length > 256 || frames(next.clips) * audio.channels > maxSamples) {
      haptic.warning();
      setWarning("This edit exceeds the track limit. Shorten it or use fewer than 256 clips.");
      return;
    }
    haptic.snap();
    setWarning("");
    select(a, b);
    onEdit(next);
  }
  const before = sliceClips(clips, 0, start);
  const selected = sliceClips(clips, start, end);
  const after = sliceClips(clips, end, total);
  const splitPoint = cursor;
  const boundaries = [0];
  for (const clip of clips) boundaries.push(boundaries.at(-1)! + clip.end - clip.start);
  const active = Math.max(
    0,
    boundaries.findLastIndex((n) => n <= Math.min(chosen ? start : cursor, total - 1)),
  );
  const clipStart = boundaries[active];
  const clipEnd = boundaries[active + 1];
  const canTrimHead = !previewOriginal && cursor > clipStart && cursor < clipEnd;
  const canCutOrTrim = !previewOriginal && ((chosen && end - start < total) || clips.length > 1);
  const split = () =>
    commit([...sliceClips(clips, 0, splitPoint), ...sliceClips(clips, splitPoint, total)], splitPoint);
  const trimStart = () =>
    canTrimHead && commit([...sliceClips(clips, 0, clipStart), ...sliceClips(clips, cursor, total)], clipStart);
  const trimEnd = () =>
    canTrimHead && commit([...sliceClips(clips, 0, cursor), ...sliceClips(clips, clipEnd, total)], cursor);
  const cut = () => {
    if (chosen && end - start < total) {
      commit([...before, ...after], start);
    } else if (clips.length > 1) {
      const next = clips.filter((_, i) => i !== active);
      commit(next, Math.min(clipStart, frames(next)));
    }
  };
  const trim = () => {
    if (chosen && end - start < total) commit(selected);
    else if (clips.length > 1) commit([clips[active]]);
  };
  const duplicate = () => {
    if (chosen) {
      commit([...before, ...selected, ...selected, ...after], end, end + end - start);
    } else {
      const next = clips.slice();
      next.splice(active + 1, 0, clips[active]);
      commit(next, clipEnd);
    }
  };
  const markIn = () => {
    if (cursor >= total) return;
    haptic.tap();
    stop();
    setRange({ start: cursor, end: chosen && end > cursor ? end : total });
  };
  const markOut = () => {
    if (cursor <= 0) return;
    haptic.tap();
    stop();
    setRange({ start: chosen && start < cursor ? start : 0, end: cursor });
  };
  const clamp = (n: number) => Math.max(0, Math.min(total, n));
  const position = (event: PointerEvent<HTMLDivElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    return clamp(Math.round(((event.clientX - rect.left) / rect.width) * total));
  };
  function pointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || !event.isPrimary) return;
    const el = event.currentTarget;
    el.setPointerCapture(event.pointerId);
    el.focus({ preventScroll: true });
    const handle = (event.target as HTMLElement).dataset.handle;
    const frame = position(event);
    const mode = handle ? "handle" : event.shiftKey ? "select" : "scrub";
    const resume = playing && mode === "scrub";
    const tol = Math.max(1, Math.round(total * 0.005));
    dragSnap.current = boundaries.find((b) => Math.abs(frame - b) <= tol) ?? null;
    drag.current = {
      anchor: handle === "start" ? end : handle === "end" ? start : frame,
      x: event.clientX,
      mode,
      resume,
    };
    if (mode === "select") select(frame);
    else if (mode === "scrub") seek(frame, false);
    else stop();
  }
  function pointerMove(event: PointerEvent<HTMLDivElement>) {
    const d = drag.current;
    if (!d || !event.isPrimary) return;
    const frame = position(event);
    const tol = Math.max(1, Math.round(total * 0.005));
    const hit = boundaries.find((b) => Math.abs(frame - b) <= tol) ?? null;
    if (hit !== null && hit !== dragSnap.current) haptic.snap();
    dragSnap.current = hit;
    if (d.mode === "scrub") {
      setCursor(frame);
      return;
    }
    if (d.mode === "select" && Math.abs(event.clientX - d.x) < 3) return;
    const a = Math.min(d.anchor, frame);
    setRange({ start: a, end: Math.max(d.anchor, frame) });
    setCursor(a);
  }
  function move(index: number, target: number) {
    if (
      !Number.isInteger(index) ||
      index < 0 ||
      index >= clips.length ||
      target === index ||
      target < 0 ||
      target >= clips.length
    )
      return;
    const sequence = clips.slice();
    sequence.splice(target, 0, ...sequence.splice(index, 1));
    const a = frames(sequence.slice(0, target));
    commit(sequence, a, a + sequence[target].end - sequence[target].start);
  }
  useLayoutEffect(() => {
    const el = scroll.current!;
    if (pendingZoomAnchor.current) {
      const anchor = pendingZoomAnchor.current;
      pendingZoomAnchor.current = null;
      el.scrollLeft = Math.max(0, anchor.frac * el.scrollWidth - anchor.pointerX);
      return;
    }
    const x = (cursor / total) * el.scrollWidth;
    if (x < el.scrollLeft || x > el.scrollLeft + el.clientWidth) el.scrollLeft = x - el.clientWidth * 0.25;
  }, [zoom, cursor, total]);
  const onWheelZoom = useEffectEvent((e: WheelEvent) => {
    if (!e.ctrlKey && !e.metaKey) return;
    const el = scroll.current;
    if (!el) return;
    e.preventDefault();
    const rect = el.getBoundingClientRect();
    const pointerX = e.clientX - rect.left;
    const frac = el.scrollWidth > 0 ? (el.scrollLeft + pointerX) / el.scrollWidth : 0;
    const nextZoom = Math.max(1, Math.min(16, Number((zoom * Math.exp(-e.deltaY * 0.004)).toFixed(2))));
    if (nextZoom === zoom) return;
    pendingZoomAnchor.current = { frac, pointerX };
    setZoom(nextZoom);
  });
  useEffect(() => {
    const el = scroll.current;
    if (!el) return;
    el.addEventListener("wheel", onWheelZoom, { passive: false });
    return () => el.removeEventListener("wheel", onWheelZoom);
  }, []);
  const handleGlobalKey = useEffectEvent((e: KeyboardEvent) => {
    const typing = (target: EventTarget | null) =>
      target instanceof HTMLElement &&
      !!target.closest("input:not([type=range],[type=checkbox],[type=radio]),select,textarea,[contenteditable]");
    if (document.querySelector("dialog[open]") || e.defaultPrevented || e.altKey || typing(e.target)) return;
    if (e.ctrlKey || e.metaKey) {
      if (e.key.toLowerCase() === "z") {
        e.preventDefault();
        commit(e.shiftKey ? "redo" : "undo");
      }
      return;
    }
    const onRangeOrTabs = (target: EventTarget | null) =>
      target instanceof HTMLElement &&
      !!target.closest("input[type=range],select,[role=tablist],[role=radiogroup]");
    if (e.key === "Escape" && chosen) {
      e.preventDefault();
      select(start);
      return;
    }
    if (e.key === " ") {
      e.preventDefault();
      if (!e.repeat) void play();
      return;
    }
    if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && !onRangeOrTabs(e.target)) {
      e.preventDefault();
      e.stopPropagation();
      seek(
        clamp(
          cursor + Math.round(rate * (e.shiftKey ? 1 : 0.1)) * (e.key === "ArrowRight" ? 1 : -1),
        ),
      );
      return;
    }
    if ((e.key === "Home" || e.key === "End") && !onRangeOrTabs(e.target)) {
      e.preventDefault();
      e.stopPropagation();
      seek(e.key === "End" ? total : 0);
      return;
    }
    if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      if (!e.repeat) cut();
    }
    if (!e.repeat) {
      const lower = e.key.toLowerCase();
      if (lower === "s") split();
      if (lower === "q") trimStart();
      if (lower === "w") trimEnd();
      if (lower === "i") markIn();
      if (lower === "o") markOut();
    }
  });
  const handleGlobalKeyUp = useEffectEvent((e: KeyboardEvent) => {
    const typing = (target: EventTarget | null) =>
      target instanceof HTMLElement &&
      !!target.closest("input:not([type=range],[type=checkbox],[type=radio]),select,textarea,[contenteditable]");
    if (e.key === " " && !document.querySelector("dialog[open]") && !typing(e.target)) e.preventDefault();
  });
  useEffect(() => {
    window.addEventListener("keydown", handleGlobalKey, true);
    window.addEventListener("keyup", handleGlobalKeyUp, true);
    return () => {
      window.removeEventListener("keydown", handleGlobalKey, true);
      window.removeEventListener("keyup", handleGlobalKeyUp, true);
    };
  }, []);
  const ticks = zoom * 6;
  const pct = (frame: number) => (100 * frame) / total + "%";
  const origDuration = audio.length / rate;
  const editDuration = total / rate;
  const deltaSec = editDuration - origDuration;
  const showDelta = !previewOriginal && Math.abs(deltaSec) >= 0.05;
  const formatDelta = (delta: number) => {
    const abs = Math.abs(delta);
    return (delta < 0 ? "−" : "+") + timecode(abs, abs < 1 ? 1 : 0);
  };
  return (
    <section className="audio-editor" aria-label="Audio editor">
      <div className="audio-top">
        <div className="audio-group">
          <button
            className="icon"
            aria-label="Undo"
            title="Undo"
            disabled={!timeline.past.length}
            onClick={() => commit("undo")}
          >
            <Undo2 />
          </button>
          <button
            className="icon"
            aria-label="Redo"
            title="Redo"
            disabled={!timeline.future.length}
            onClick={() => commit("redo")}
          >
            <Redo2 />
          </button>
        </div>
        <div className="audio-group edit-tools">
          <button title="Trim clip start to playhead (Q)" disabled={!canTrimHead} onClick={trimStart}>
            <ArrowLeftToLine />
            Trim start
          </button>
          <button title="Trim clip end from playhead (W)" disabled={!canTrimHead} onClick={trimEnd}>
            <ArrowRightToLine />
            Trim end
          </button>
          <i className="tool-sep" aria-hidden="true" />
          <button
            title="Split at playhead (S)"
            disabled={previewOriginal || boundaries.includes(splitPoint)}
            onClick={split}
          >
            <SplitSquareHorizontal />
            Split
          </button>
          <button
            title={chosen ? "Remove selection (Delete)" : "Delete selected clip (Delete)"}
            disabled={!canCutOrTrim}
            onClick={cut}
          >
            <Scissors />
            Cut
          </button>
          <button
            title={chosen ? "Keep only selection" : "Keep only selected clip"}
            disabled={!canCutOrTrim}
            onClick={trim}
          >
            <Crop />
            Trim
          </button>
          <button
            className="icon"
            aria-label="Duplicate selection"
            title={chosen ? "Duplicate selection" : "Duplicate clip"}
            disabled={previewOriginal}
            onClick={duplicate}
          >
            <CopyPlus />
          </button>
        </div>
        <div className="audio-group zoom">
          <button
            className="icon"
            aria-label="Zoom out"
            disabled={zoom <= 1}
            onClick={() => {
              haptic.tap();
              setZoom(Math.max(1, zoom / 2));
            }}
          >
            <Minus />
          </button>
          <button
            title="Fit track"
            aria-label="Fit track"
            onClick={() => {
              haptic.tap();
              setZoom(1);
            }}
          >
            {Number(zoom.toFixed(1))}×
          </button>
          <button
            className="icon"
            aria-label="Zoom in"
            disabled={zoom >= 16}
            onClick={() => {
              haptic.tap();
              setZoom(Math.min(16, zoom * 2));
            }}
          >
            <Plus />
          </button>
        </div>
      </div>
      <div className="audio-body">
        <div ref={scroll} className="wave-scroll">
          <div className="wave-track" style={{ width: zoom * 100 + "%" }}>
            <div className="time-ruler" aria-hidden="true">
              {Array.from({ length: ticks + 1 }, (_, i) => (
                <span key={i} style={{ left: (i * 100) / ticks + "%" }}>
                  {timecode(
                    ((total / rate) * i) / ticks,
                    total / rate / ticks < 0.1 ? 3 : (total / rate / ticks) % 1 ? 1 : 0,
                  )}
                </span>
              ))}
            </div>
            <div
              className="wave"
              tabIndex={0}
              role="slider"
              aria-label="Audio position"
              aria-valuemin={0}
              aria-valuemax={total / rate}
              aria-valuenow={cursor / rate}
              aria-valuetext={timecode(cursor / rate)}
              style={{ "--progress": pct(cursor) } as CSSProperties}
              onPointerDown={pointerDown}
              onPointerMove={pointerMove}
              onPointerUp={(e) => {
                const d = drag.current;
                pointerMove(e);
                drag.current = null;
                if (d?.resume && e.isPrimary) {
                  const frame = position(e);
                  if (frame < total || loop) void play(frame);
                }
              }}
              onLostPointerCapture={() => (drag.current = null)}
              onDoubleClick={() => {
                if (clips.length > 1) select(boundaries[active], boundaries[active + 1]);
              }}
            >
              <Wave
                audio={audio}
                clips={clips}
                zoom={zoom}
                gainDb={gainDb ?? 0}
                fadeIn={fadeIn ?? 0}
                fadeOut={fadeOut ?? 0}
                previewOriginal={previewOriginal}
              />
              {clips.length > 1 && !chosen && (
                <i className="clip-active" style={{ left: pct(clipStart), width: pct(clipEnd - clipStart) }} />
              )}
              {boundaries.slice(1, -1).map((n) => (
                <i key={n} className="splice" style={{ left: pct(n) }} />
              ))}
              {chosen && (
                <div className="wave-range" style={{ left: pct(start), width: pct(end - start) }}>
                  <i data-handle="start" />
                  <i data-handle="end" />
                </div>
              )}
              <i className="playhead" style={{ left: pct(cursor) }} />
            </div>
          </div>
        </div>
        <div className="transport">
          <button
            className="icon"
            title="Go to start"
            aria-label="Go to start"
            onClick={() => {
              haptic.tap();
              seek(0);
            }}
          >
            <SkipBack size={19} />
          </button>
          <button
            className="primary audio-play"
            aria-label={preparing ? "Preparing playback" : playing ? "Pause" : "Play"}
            title={preparing ? "Preparing playback…" : playing ? "Pause" : "Play"}
            aria-busy={preparing || undefined}
            disabled={preparing}
            onClick={() => {
              haptic.tap();
              void play();
            }}
          >
            {preparing ? (
              <LoaderCircle className="spin" size={19} />
            ) : playing ? (
              <Pause size={19} fill="currentColor" />
            ) : (
              <Play size={19} fill="currentColor" />
            )}
          </button>
          <div className="clock">
            <strong>{timecode(cursor / rate)}</strong>
            <span>/ {timecode(total / rate)}</span>
          </div>
          <button
            className="icon"
            title={chosen ? "Loop selection" : "Loop track"}
            aria-pressed={loop}
            aria-label="Loop playback"
            onClick={() => {
              haptic.tap();
              const next = !loop;
              setLoop(next);
              if (playing) {
                stop();
                void play(cursor, next);
              }
            }}
          >
            <Repeat size={18} />
          </button>
        </div>
        <div className="selection">
          <button className="quiet" title="Mark In at playhead (I)" disabled={cursor >= total} onClick={markIn}>
            In
          </button>
          <TimeField
            label="Start"
            position={start}
            rate={rate}
            change={(n) => select(clamp(n), chosen ? Math.max(clamp(n), end) : clamp(n))}
          />
          <TimeField
            label="End"
            position={end}
            rate={rate}
            change={(n) => select(Math.min(start, clamp(n)), clamp(n))}
          />
          <button className="quiet" title="Mark Out at playhead (O)" disabled={cursor <= 0} onClick={markOut}>
            Out
          </button>
          <button
            className="quiet"
            onClick={() => {
              haptic.tap();
              if (chosen) select(start);
              else select(0, total);
            }}
          >
            {chosen ? "Clear" : "Select all"}
          </button>
        </div>
        {clips.length > 1 && (
          <div className="arrange">
            <div className="line">
              <h2>Clips</h2>
              <div className="audio-group">
                <button
                  className="icon"
                  title="Move clip left"
                  aria-label="Move clip left"
                  disabled={active === 0}
                  onClick={() => move(active, active - 1)}
                >
                  <ArrowLeft />
                </button>
                <button
                  className="icon"
                  title="Move clip right"
                  aria-label="Move clip right"
                  disabled={active === clips.length - 1}
                  onClick={() => move(active, active + 1)}
                >
                  <ArrowRight />
                </button>
              </div>
            </div>
            <div className="clips">
              {clips.map((clip, i) => (
                <button
                  key={i}
                  draggable
                  className={dropTarget === i ? "drop-target" : undefined}
                  aria-label={"Clip " + (i + 1)}
                  aria-pressed={i === active}
                  onClick={() => {
                    haptic.tap();
                    select(boundaries[i]);
                  }}
                  onDragStart={(e) => e.dataTransfer.setData("application/x-filesmith-clip", String(i))}
                  onDragEnter={(e) => {
                    e.preventDefault();
                    setDropTarget(i);
                  }}
                  onDragOver={(e) => e.preventDefault()}
                  onDragLeave={(e) => {
                    if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
                    setDropTarget((prev) => (prev === i ? undefined : prev));
                  }}
                  onDragEnd={() => setDropTarget(undefined)}
                  onDrop={(e) => {
                    setDropTarget(undefined);
                    const index = e.dataTransfer.getData("application/x-filesmith-clip");
                    if (index !== "") {
                      e.preventDefault();
                      move(Number(index), i);
                    }
                  }}
                >
                  <GripVertical />
                  {i + 1}
                  <span>{timecode((clip.end - clip.start) / rate, 1)}</span>
                </button>
              ))}
            </div>
          </div>
        )}
        <p className={warning ? "warning" : ""}>
          {warning ||
            (previewOriginal
              ? "Previewing the original recording. Turn off Preview original to edit."
              : clips.length > 1
                ? "Drag clips to reorder. Cut removes the selected clip."
                : chosen
                  ? "Trim keeps the selection. Cut removes it."
                  : "Drag to seek · Shift+drag or Mark In/Out to select a range.")}
        </p>
      </div>
      <div className="audio-details">
        <span>
          <AudioLines />
          {formatLabel(audio.format)} · {(audio.sourceSampleRate ?? rate) / 1000} kHz ·{" "}
          {audio.channels === 1 ? "Mono" : "Stereo"}
          {showDelta && (
            <em
              className="audio-delta"
              title={`Original ${timecode(origDuration, 0)} · Edited ${timecode(editDuration, 0)}`}
            >
              {formatDelta(deltaSec)}
            </em>
          )}
        </span>
        {chosen && <span>{timecode((end - start) / rate)} selected</span>}
        <button
          className="quiet listen"
          aria-pressed={previewOriginal}
          disabled={!previewOriginal && !output}
          title="Listen to the original recording without edits or effects"
          onClick={togglePreview}
        >
          <Headphones />
          Preview original
        </button>
      </div>
    </section>
  );
}
