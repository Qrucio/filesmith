import { useEffectEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Eye,
  Pause,
  Play,
  Redo2,
  Repeat,
  Scissors,
  SkipBack,
  Trash2,
  Undo2,
  Volume2,
  VolumeX,
} from "lucide-react";
import {
  editTimeline,
  frames,
  parseTime,
  sliceClips,
  timecode,
  type Clip,
  type Timeline,
} from "../lib/audio-edits";
import { codecs, geometry, type Codec, type VideoInfo } from "../lib/video-plan";
import { thumbnails } from "../lib/video";
import { haptic } from "../lib/haptics";
import type { Doc } from "../lib/types";
import "../styles/video.css";

type Props = { doc: Doc; onEdit: (timeline: Timeline) => void };

function locate(clips: Clip[], cursor: number) {
  let offset = 0;
  for (const [index, clip] of clips.entries()) {
    const end = offset + (clip.end - clip.start);
    if (cursor < end || index === clips.length - 1)
      return { index, offset, end, source: clip.start + (cursor - offset) };
    offset = end;
  }
  throw new Error("Empty timeline");
}

const speeds = [0.5, 1, 1.25, 1.5, 2];

function Editor({ doc, info, onEdit }: Props & { info: VideoInfo }) {
  const monitor = useRef<HTMLVideoElement>(null);
  const cancelDraft = useRef(false);
  const [originalFor, setOriginalFor] = useState<Blob | null>(null);
  const [loop, setLoop] = useState(false);
  const [muted, setMuted] = useState(false);
  const [speed, setSpeed] = useState(1);
  const [hover, setHover] = useState<{ pct: number; time: number }>();
  const [playing, setPlaying] = useState(false);
  const [cursor, setCursor] = useState(0);
  const [mark, setMark] = useState<number>();
  const [draft, setDraft] = useState<string>();
  const [images, setImages] = useState<string[]>([]);
  const [warning, setWarning] = useState("");
  const settings = doc.preferences.video;
  const initial = [{ start: 0, end: info.duration }];
  const timeline = doc.timeline ?? { clips: initial, past: [], future: [] };
  const resultBlob = doc.result?.video ? doc.result.blob : undefined;
  const showingOriginal = !!resultBlob && originalFor === resultBlob;
  const output = !showingOriginal ? resultBlob : undefined;
  const media = output ?? doc.file;
  const draftPreview = !showingOriginal && !output && !doc.result?.original;
  const forceMuted = draftPreview && !!settings?.mute;
  const effectiveMuted = muted || forceMuted;
  const crop = draftPreview && geometry(info, settings ?? {}).crop;
  useLayoutEffect(() => {
    const el = monitor.current!;
    el.muted = effectiveMuted;
    el.volume = draftPreview ? (settings?.volume ?? 100) / 100 : 1;
    el.playbackRate = speed;
  }, [effectiveMuted, draftPreview, settings?.volume, speed]);
  const clips = showingOriginal ? initial : timeline.clips;
  const total = frames(clips);
  const here = locate(clips, cursor);
  const position = useRef(0);
  const currentClip = useRef(0);
  const resume = useRef(false);
  const lastSnap = useRef<number | null>(null);
  const step = 1 / info.fps;

  useEffect(() => {
    if (info.issue) return;
    const controller = new AbortController();
    const urls: string[] = [];
    void thumbnails(doc.file, controller.signal, ({ index, total, blob }) => {
      if (controller.signal.aborted) return;
      // Reserve every slot up front so later frames never move earlier ones.
      urls.length = total;
      urls[index] = URL.createObjectURL(blob);
      setImages(urls.slice());
    }).catch(() => {}); // Playback and export work without a filmstrip.
    return () => {
      controller.abort();
      urls.forEach((url) => URL.revokeObjectURL(url));
    };
  }, [doc.file, info.issue]);

  function seek(time: number) {
    const value = Math.min(total, Math.max(0, time));
    const at = locate(clips, value);
    currentClip.current = at.index;
    position.current = value;
    setCursor(value);
    const el = monitor.current!;
    el.currentTime = output ? value : at.source;
  }
  function play() {
    const el = monitor.current!;
    if (!el.paused) {
      el.pause();
      return;
    }
    if (position.current >= total - 0.001) seek(0);
    void el.play().catch((err) => {
      if (err.name !== "AbortError") setWarning("Playback unavailable here. Try a different output format.");
    });
  }
  const sourceReady = useRef(true);
  const loaded = useEffectEvent(() => {
    sourceReady.current = true;
    if (monitor.current) monitor.current.playbackRate = speed;
    setWarning("");
    seek(position.current);
    if (resume.current) {
      resume.current = false;
      play();
    }
  });
  useLayoutEffect(() => {
    const el = monitor.current!;
    sourceReady.current = false;
    const url = URL.createObjectURL(media);
    el.src = url;
    const ready = () => loaded();
    el.addEventListener("loadedmetadata", ready);
    return () => {
      resume.current = !el.paused;
      el.removeEventListener("loadedmetadata", ready);
      el.pause();
      URL.revokeObjectURL(url);
    };
  }, [media]);
  const syncTimeline = useEffectEvent(() => {
    if (sourceReady.current && monitor.current!.readyState >= 1) seek(position.current);
  });
  useLayoutEffect(() => {
    syncTimeline();
  }, [doc.timeline]);

  const updateCursor = useEffectEvent(() => {
    const el = monitor.current!;
    if (!el.seeking && !el.paused) {
      const i = currentClip.current;
      const clip = clips[i];
      if (!output && clip && el.currentTime >= clip.end) {
        if (i + 1 < clips.length) seek(frames(clips.slice(0, i + 1)));
        else if (loop) seek(0);
        else {
          el.pause();
          seek(total);
        }
      } else if (clip) {
        const time = output ? el.currentTime : frames(clips.slice(0, i)) + el.currentTime - clip.start;
        position.current = Math.min(total, Math.max(0, time));
        setCursor(position.current);
      }
    }
  });
  useEffect(() => {
    if (!playing) return;
    let handle = 0;
    let previous = -Infinity;
    const tick = (now: number) => {
      if (now - previous >= 32) {
        updateCursor();
        previous = now;
      }
      handle = requestAnimationFrame(tick);
    };
    tick(performance.now());
    return () => cancelAnimationFrame(handle);
  }, [playing]);

  function compare() {
    haptic.tap();
    setMark(undefined);
    if (showingOriginal) {
      let offset = 0;
      let best: number | undefined;
      let bestDist = Infinity;
      for (const clip of timeline.clips) {
        if (cursor >= clip.start && cursor <= clip.end) {
          best = offset + cursor - clip.start;
          break;
        }
        const len = clip.end - clip.start;
        const startDist = Math.abs(cursor - clip.start);
        if (startDist < bestDist) {
          bestDist = startDist;
          best = offset;
        }
        const endDist = Math.abs(cursor - clip.end);
        if (endDist < bestDist) {
          bestDist = endDist;
          best = offset + len;
        }
        offset += len;
      }
      position.current = best ?? 0;
    } else position.current = here.source;
    setCursor(position.current);
    setOriginalFor(showingOriginal || !resultBlob ? null : resultBlob);
  }

  function edit(next: Clip[] | "undo" | "redo", to = cursor) {
    const changed = editTimeline(timeline, next);
    if (changed === timeline || showingOriginal) return;
    haptic.tap();
    setMark(undefined);
    monitor.current?.pause();
    position.current = Math.min(to, frames(changed.clips));
    setCursor(position.current);
    onEdit(changed);
  }

  function move(direction: number) {
    const index = here.index;
    const reordered = [...clips];
    const adjacent = reordered[index + direction];
    reordered.splice(index + direction, 0, ...reordered.splice(index, 1));
    edit(reordered, cursor + direction * (adjacent.end - adjacent.start));
  }

  const from = Math.min(mark ?? cursor, cursor);
  const to = Math.max(mark ?? cursor, cursor);
  const before = cursor - here.offset >= step * 0.99;
  const after = here.end - cursor >= step * 0.99;
  const split = () => edit([...sliceClips(clips, 0, cursor), ...sliceClips(clips, cursor, total)]);

  const handleKey = useEffectEvent((e: KeyboardEvent) => {
    if (
      e.defaultPrevented ||
      e.altKey ||
      document.querySelector("dialog[open]") ||
      (e.target instanceof HTMLElement &&
        e.target.closest("select,textarea,[contenteditable],input:not(.video-seek)"))
    )
      return;
    if (e.ctrlKey || e.metaKey) {
      if (e.key.toLowerCase() === "z" && !showingOriginal) {
        e.preventDefault();
        edit(e.shiftKey ? "redo" : "undo");
      }
      return;
    }
    const lower = e.key.toLowerCase();
    if (e.key === " " || lower === "k") {
      e.preventDefault();
      if (!e.repeat) play();
    } else if (lower === "j") {
      e.preventDefault();
      seek(cursor - 1);
    } else if (lower === "l") {
      e.preventDefault();
      seek(cursor + 1);
    } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      if (e.target instanceof HTMLElement && e.target.classList.contains("video-seek")) return;
      e.preventDefault();
      const delta = e.shiftKey ? 1 : step;
      seek(cursor + (e.key === "ArrowLeft" ? -delta : delta));
    } else if (lower === "m" && !e.repeat && !forceMuted) {
      e.preventDefault();
      haptic.tap();
      setMuted((v) => !v);
    } else if (lower === "s" && !e.repeat && !showingOriginal && before && after) {
      e.preventDefault();
      split();
    } else if (lower === "i" && !e.repeat && !showingOriginal) {
      e.preventDefault();
      haptic.tap();
      monitor.current?.pause();
      setMark(cursor);
    } else if (lower === "o" && !e.repeat && !showingOriginal) {
      e.preventDefault();
      if (mark !== undefined && to - from >= step && total - (to - from) >= step) {
        edit([...sliceClips(clips, 0, from), ...sliceClips(clips, to, total)], from);
      } else {
        haptic.tap();
        monitor.current?.pause();
        setMark(cursor);
      }
    } else if ((e.key === "Delete" || e.key === "Backspace") && !e.repeat && !showingOriginal) {
      if (mark !== undefined && to - from >= step && total - (to - from) >= step) {
        e.preventDefault();
        edit([...sliceClips(clips, 0, from), ...sliceClips(clips, to, total)], from);
      } else if (clips.length > 1) {
        e.preventDefault();
        edit(
          clips.filter((_, i) => i !== here.index),
          here.offset,
        );
      }
    } else if (e.key === "Escape" && mark !== undefined) {
      e.preventDefault();
      haptic.tap();
      setMark(undefined);
    }
  });
  useEffect(() => {
    window.addEventListener("keydown", handleKey);
    return () => window.removeEventListener("keydown", handleKey);
  }, []);

  const boundaries = [0];
  for (const clip of clips) boundaries.push(boundaries.at(-1)! + clip.end - clip.start);
  const scrub = (next: number) => {
    const prev = position.current;
    const tol = Math.max(step, total * 0.005);
    const hit =
      next <= 0
        ? 0
        : next >= total
          ? total
          : boundaries.find(
              (b) =>
                b > 0 &&
                b < total &&
                ((prev < b && next >= b) || (prev > b && next <= b) || Math.abs(next - b) <= tol),
            );
    if (hit !== undefined && hit !== lastSnap.current) {
      haptic.snap();
      lastSnap.current = hit;
    } else if (hit === undefined) {
      lastSnap.current = null;
    }
    seek(next);
  };
  const active = doc.result?.video && !showingOriginal ? doc.result : undefined;
  const codec = active?.video?.codec ?? info.codec;
  const hoverSource = hover ? locate(clips, hover.time).source : 0;
  const hoverThumb =
    hover && images.length && info.duration > 0
      ? images[Math.min(images.length - 1, Math.max(0, Math.floor((hoverSource / info.duration) * images.length)))]
      : undefined;
  const hoverRange = hover && mark !== undefined ? Math.abs(hover.time - mark) : undefined;
  return (
    <section className="video-editor" aria-label="Video editor">
      <div className="line video-meta">
        <span>
          {active?.width ?? info.width} × {active?.height ?? info.height} ·{" "}
          {codecs[codec as Codec] ?? codec.toUpperCase()} ·{" "}
          {Number(Math.min((active && settings?.fps) || info.fps, info.fps).toFixed(2))} fps
        </span>
        <button
          className="quiet"
          aria-pressed={showingOriginal}
          disabled={!showingOriginal && !resultBlob}
          onClick={compare}
        >
          <Eye />
          Preview original
        </button>
      </div>
      <div className="video-monitor">
        <video
          ref={monitor}
          playsInline
          preload="metadata"
          style={
            crop
              ? {
                  width: "min(100%, " + (100 * crop.width) / crop.height + "cqh)",
                  height: "min(100%, " + (100 * crop.height) / crop.width + "cqw)",
                  objectFit: "cover",
                  objectPosition: (settings?.position ?? 50) + "% " + (settings?.position ?? 50) + "%",
                }
              : undefined
          }
          onClick={() => {
            haptic.tap();
            play();
          }}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
          onError={() => setWarning("This browser can’t preview the current format.")}
          onEnded={() => {
            const next = currentClip.current + 1;
            if (!output && next < clips.length) {
              seek(frames(clips.slice(0, next)));
              play();
            } else if (loop) {
              seek(0);
              play();
            } else seek(total);
          }}
        />
        {warning && <p className="badge">{warning}</p>}
        {draftPreview && <span className="badge left">Source preview</span>}
      </div>
      <div className="video-transport">
        <button
          className="icon"
          title="Go to start"
          aria-label="Go to start"
          onClick={() => {
            haptic.tap();
            seek(0);
          }}
        >
          <SkipBack />
        </button>
        <button
          className="primary"
          title={playing ? "Pause (Space)" : "Play (Space)"}
          aria-label={playing ? "Pause" : "Play"}
          onClick={() => {
            haptic.tap();
            play();
          }}
        >
          {playing ? <Pause /> : <Play />}
        </button>
        <button
          className="icon"
          title="Loop"
          aria-label="Loop"
          aria-pressed={loop}
          onClick={() => {
            haptic.tap();
            setLoop(!loop);
          }}
        >
          <Repeat />
        </button>
        <button
          className="icon"
          title={forceMuted ? "Muted by output settings" : effectiveMuted ? "Unmute (M)" : "Mute (M)"}
          aria-label={effectiveMuted ? "Unmute" : "Mute"}
          aria-pressed={effectiveMuted}
          disabled={forceMuted}
          onClick={() => {
            haptic.tap();
            setMuted((v) => !v);
          }}
        >
          {effectiveMuted ? <VolumeX /> : <Volume2 />}
        </button>
        <select
          className="video-speed"
          aria-label="Playback speed"
          title="Playback speed"
          value={speed}
          onChange={(e) => {
            haptic.tap();
            setSpeed(Number(e.target.value));
          }}
        >
          {speeds.map((s) => (
            <option key={s} value={s}>
              {s}×
            </option>
          ))}
        </select>
        <label>
          <input
            aria-label="Playhead time"
            value={draft ?? timecode(cursor)}
            onFocus={(e) => {
              cancelDraft.current = false;
              monitor.current?.pause();
              e.target.select();
            }}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                cancelDraft.current = true;
                setDraft(undefined);
                e.currentTarget.blur();
              }
            }}
            onBlur={() => {
              if (cancelDraft.current) {
                cancelDraft.current = false;
                return;
              }
              const value = parseTime(draft ?? "");
              if (Number.isFinite(value)) seek(value);
              setDraft(undefined);
            }}
          />{" "}
          / {timecode(total)}
        </label>
      </div>
      <div className="video-timeline">
        <div className="video-scale">
          {[0, 0.25, 0.5, 0.75, 1].map((n) => (
            <span key={n}>{timecode(total * n, total < 10 ? 1 : 0)}</span>
          ))}
        </div>
        <div className="filmstrip">
          {(() => {
            const seen = new Map<string, number>();
            return clips.map((clip, i) => {
              const baseKey = `${clip.start}-${clip.end}`;
              const dup = seen.get(baseKey) ?? 0;
              seen.set(baseKey, dup + 1);
              const clipKey = dup ? `${baseKey}-${dup}` : baseKey;
              const length = clip.end - clip.start;
              const count = Math.max(1, Math.round((12 * length) / total));
              return (
                <div key={clipKey} className={here.index === i ? "current" : ""} style={{ flex: length }}>
                  {!!images.length &&
                    Array.from({ length: count }, (_, j) => (
                      <img
                        key={j}
                        alt=""
                        src={
                          images[
                            Math.min(
                              images.length - 1,
                              Math.floor(((clip.start + (j * length) / count) / info.duration) * images.length),
                            )
                          ]
                        }
                      />
                    ))}
                  {clips.length > 1 && <span>{i + 1}</span>}
                </div>
              );
            });
          })()}
        </div>
        {mark !== undefined && (
          <span
            className="video-range"
            style={{ left: (from / total) * 100 + "%", width: ((to - from) / total) * 100 + "%" }}
          />
        )}
        {hover && (
          <div
            className="video-hover"
            style={{
              left: hoverThumb
                ? `clamp(62px, ${hover.pct}%, calc(100% - 62px))`
                : `${Math.max(4, Math.min(96, hover.pct))}%`,
            }}
            aria-hidden="true"
          >
            {hoverThumb && <img className="video-hover-thumb" src={hoverThumb} alt="" />}
            <span className="video-hover-time">
              {timecode(hover.time)}
              {hoverRange !== undefined && (
                <span className="video-hover-dur"> · {timecode(hoverRange, 1)}</span>
              )}
            </span>
          </div>
        )}
        <i style={{ left: (cursor / total) * 100 + "%" }} />
        <input
          type="range"
          className="video-seek"
          aria-label="Video timeline"
          min={0}
          max={total}
          step="any"
          value={cursor}
          aria-valuetext={timecode(cursor)}
          onPointerMove={(e) => {
            if (e.pointerType !== "mouse") return;
            const rect = e.currentTarget.getBoundingClientRect();
            const frac = rect.width > 0 ? Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)) : 0;
            setHover({ pct: frac * 100, time: frac * total });
          }}
          onPointerLeave={() => setHover(undefined)}
          onPointerCancel={() => setHover(undefined)}
          onPointerDown={() => {
            const tol = Math.max(step, total * 0.005);
            lastSnap.current = boundaries.find((b) => Math.abs(position.current - b) <= tol) ?? null;
          }}
          onChange={(e) => scrub(+e.target.value)}
          onKeyDown={(e) => {
            if (["ArrowLeft", "ArrowRight"].includes(e.key)) {
              e.preventDefault();
              const delta = e.shiftKey ? 1 : step;
              seek(cursor + (e.key === "ArrowLeft" ? -delta : delta));
            }
          }}
        />
      </div>
      <div className="video-tools">
        <div>
          {mark === undefined ? (
            <>
              <button
                disabled={showingOriginal || !before || !after}
                title="Split at playhead (S)"
                onClick={split}
              >
                <Scissors />
                Split
              </button>
              <button
                disabled={
                  showingOriginal || cursor < step || total - cursor < step || (!after && cursor !== here.end)
                }
                title="Discard everything before the playhead"
                onClick={() => edit(sliceClips(clips, cursor, total), 0)}
              >
                Trim start
              </button>
              <button
                disabled={
                  showingOriginal ||
                  cursor < step ||
                  total - cursor < step ||
                  (!before && cursor !== here.offset)
                }
                title="Discard everything after the playhead"
                onClick={() => edit(sliceClips(clips, 0, cursor))}
              >
                Trim end
              </button>
              <button
                disabled={showingOriginal}
                title="Mark one end of a range, then seek to the other (I)"
                onClick={() => {
                  haptic.tap();
                  monitor.current?.pause();
                  setMark(cursor);
                }}
              >
                Mark
              </button>
            </>
          ) : (
            <>
              <button
                title="Cancel mark (Esc)"
                onClick={() => {
                  haptic.tap();
                  setMark(undefined);
                }}
              >
                Cancel
              </button>
              <button
                disabled={to - from < step || total - (to - from) < step}
                title="Remove the marked range (O)"
                onClick={() => edit([...sliceClips(clips, 0, from), ...sliceClips(clips, to, total)], from)}
              >
                <Scissors /> Cut {timecode(to - from, 2)}
              </button>
              <button
                disabled={to - from < step}
                title="Keep only the marked range"
                onClick={() => edit(sliceClips(clips, from, to), 0)}
              >
                Keep range
              </button>
            </>
          )}
        </div>
        <div className="clip-actions">
          <button
            aria-label="Move clip left"
            title="Move clip left"
            disabled={showingOriginal || !here.index}
            onClick={() => move(-1)}
          >
            <ArrowLeft />
          </button>
          <button
            aria-label="Move clip right"
            title="Move clip right"
            disabled={showingOriginal || here.index === clips.length - 1}
            onClick={() => move(1)}
          >
            <ArrowRight />
          </button>
          <button
            aria-label="Remove clip"
            title="Remove clip (Delete)"
            disabled={showingOriginal || clips.length === 1}
            onClick={() =>
              edit(
                clips.filter((_, i) => i !== here.index),
                here.offset,
              )
            }
          >
            <Trash2 />
          </button>
        </div>
        <div>
          <button
            aria-label="Undo"
            title="Undo (Ctrl+Z)"
            disabled={showingOriginal || !timeline.past.length}
            onClick={() => edit("undo")}
          >
            <Undo2 />
          </button>
          <button
            aria-label="Redo"
            title="Redo (Ctrl+Shift+Z)"
            disabled={showingOriginal || !timeline.future.length}
            onClick={() => edit("redo")}
          >
            <Redo2 />
          </button>
        </div>
      </div>
    </section>
  );
}

export default function VideoEditor(props: Props) {
  const info = props.doc.info?.video;
  return info ? (
    <Editor {...props} info={info} />
  ) : (
    <div className="stage">{props.doc.error ?? "Opening video…"}</div>
  );
}
