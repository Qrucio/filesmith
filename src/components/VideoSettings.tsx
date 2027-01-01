import { ChevronDown } from "lucide-react";
import { bytes } from "../lib/format";
import { haptic } from "../lib/haptics";
import type { Doc, Preferences } from "../lib/types";
import { codecs, geometry, videoPlan, type Codec, type VideoSettings as Settings } from "../lib/video-plan";

function Choice({
  name,
  value,
  items,
  change,
}: {
  name: string;
  value?: string | number;
  items: [string | number, string][];
  change: (value: string) => void;
}) {
  return (
    <label className="line">
      {name}
      <span className="select">
        <select
          aria-label={name}
          value={value ?? ""}
          onChange={(e) => {
            haptic.tap();
            change(e.target.value);
          }}
        >
          {items.map(([key, text]) => (
            <option key={key} value={key}>
              {text}
            </option>
          ))}
        </select>
        <ChevronDown />
      </span>
    </label>
  );
}

export function VideoSettings({
  doc,
  prefs,
  set,
}: {
  doc?: Doc;
  prefs: Preferences;
  set: (patch: Preferences) => void;
}) {
  const info = doc?.info?.video;
  const v = prefs.video ?? {};
  const update = (patch: Settings) => set({ video: { ...v, ...patch } });
  const available = info?.encoders ?? (Object.keys(codecs) as Codec[]);
  const plan =
    info &&
    doc &&
    videoPlan(info, prefs, doc.file.size, doc.timeline?.clips ?? [{ start: 0, end: info.duration }]);
  const estimatedBytes =
    plan && (plan.compress || plan.edited) && !plan.copyVideo && plan.bitrate > 0 && plan.duration > 0
      ? Math.round(((plan.bitrate + plan.audioRate) * plan.duration) / 8)
      : undefined;
  const web = available.filter((c) => c !== "avc");
  const height = info ? geometry(info, { crop: v.crop }).height : Infinity;
  const sizes = [2160, 1440, 1080, 720, 540, 480, 360, 240, 144].filter((n) => n < height || n === v.height);
  const rate = info && doc ? (doc.file.size * 8) / info.duration / 1000 : Infinity;
  const bitrates = [64, 128, 256, 500, 750, 1000, 1500, 2000, 3000, 5000, 8000, 12000, 20000].filter(
    (n) => n < rate || n === v.kbps,
  );
  const numberItems = (items: number[], suffix: string): [number, string][] =>
    items.map((n) => [n, n + suffix]);
  const slider = (key: "position" | "volume", name: string, initial: number) => {
    const value = v[key] ?? initial;
    return (
      <div className="control">
        <div className="line">
          <label htmlFor={key}>{name}</label>
          <output>{value}%</output>
        </div>
        <input
          id={key}
          type="range"
          min="0"
          max="100"
          value={value}
          style={{ backgroundSize: value + "% 100%" }}
          onChange={(e) => {
            const val = +e.target.value;
            if (val === 0 || val === 100 || val === initial) haptic.snap();
            else if (val % 25 === 0) haptic.tick();
            update({ [key]: val === initial ? undefined : val });
          }}
        />
      </div>
    );
  };
  return (
    <>
      {info?.issue && <p className="warning">{info.issue}</p>}
      {info?.extraTracks && <p className="warning">Exports use only the primary video and audio tracks.</p>}
      <div className="control">
        <div className="line">
          Video format <small>{doc?.result?.original ? "Original" : plan?.codec && codecs[plan.codec]}</small>
        </div>
        <div className="options formats" role="group" aria-label="Video format">
          {([undefined, "mp4", "webm"] as const).map((format) => (
            <button
              key={format ?? "auto"}
              aria-pressed={v.format === format}
              disabled={format === "mp4" ? !available.includes("avc") : format === "webm" && !web.length}
              onClick={() => {
                if (v.format !== format) haptic.tap();
                update({ format, codec: undefined });
              }}
            >
              {format === "mp4" ? "MP4" : format ? "WebM" : "Auto"}
            </button>
          ))}
        </div>
      </div>
      <Choice
        name="Resolution"
        value={v.height}
        items={[
          ["", (prefs.compress || prefs.ceiling) && !v.kbps ? "Automatic" : "Original"],
          ...numberItems(sizes, "p"),
        ]}
        change={(n) => update({ height: +n || undefined })}
      />
      {!v.height &&
        plan &&
        plan.shortSide >= 720 &&
        (doc?.result?.blockedReason || doc?.result?.detailWarning) && (
          <p className="warning">
            Automatic resolution stops at 720p. Decrease the resolution or raise the limit.
          </p>
        )}
      <Choice
        name="Aspect ratio"
        value={v.crop}
        items={[
          ["", "Full frame"],
          ["16:9", "16:9"],
          ["1:1", "1:1"],
          ["9:16", "9:16"],
          ["4:3", "4:3"],
        ]}
        change={(crop) =>
          update({ crop: (crop || undefined) as Settings["crop"], position: undefined, height: undefined })
        }
      />
      {v.crop && slider("position", "Crop position", 50)}
      {estimatedBytes !== undefined && plan && (
        <p className="video-estimate">
          ~{bytes(estimatedBytes)} · {plan.width} × {plan.height}
        </p>
      )}
      <details className="settings-group">
        <summary className="line" onClick={() => haptic.tap()}>
          <span>Video settings</span>
          <span>
            {v.fps ? v.fps + " fps" : "Automatic"}
            <ChevronDown size={16} />
          </span>
        </summary>
        <div className="settings-fields">
          <Choice
            name="Video codec"
            value={v.codec}
            items={[["", "Automatic"], ...available.map((c): [Codec, string] => [c, codecs[c]])]}
            change={(c) =>
              update({
                codec: (c as Codec) || undefined,
                format: !c ? v.format : c === "avc" ? "mp4" : "webm",
              })
            }
          />
          <Choice
            name="Frame rate"
            value={v.fps}
            items={[
              ["", "Original"],
              ...numberItems(
                [60, 50, 30, 25, 24, 20, 15, 12, 10].filter((n) => !info || n < info.fps || n === v.fps),
                " fps",
              ),
            ]}
            change={(n) => update({ fps: +n || undefined })}
          />
          {!prefs.ceiling && !v.kbps && (
            <Choice
              name="Video quality"
              value={v.quality}
              items={[
                ["", "Automatic"],
                ["smaller", "Smaller file"],
                ["balanced", "Balanced"],
                ["higher", "Higher quality"],
              ]}
              change={(quality) => update({ quality: (quality || undefined) as Settings["quality"] })}
            />
          )}
          {!prefs.ceiling && (
            <Choice
              name="Video bitrate"
              value={v.kbps}
              items={[["", "Automatic"], ...numberItems(bitrates, " kbps")]}
              change={(n) => update({ kbps: +n || undefined, quality: undefined })}
            />
          )}
          {plan && (plan.compress || plan.edited) && !plan.copyVideo && plan.bitrate > 0 && (
            <p>
              Target · {plan.width} × {plan.height} · {Math.round(plan.bitrate / 1000)} kbps video
            </p>
          )}
        </div>
      </details>
      {(!doc || info?.audio) && (
        <details className="settings-group">
          <summary className="line" onClick={() => haptic.tap()}>
            <span>Audio track</span>
            <span>
              {v.mute
                ? "Removed"
                : doc?.result?.video
                  ? doc.result.video.format === "mp4"
                    ? "AAC"
                    : "Opus"
                  : (info?.audio?.toUpperCase() ?? "Keep")}
              <ChevronDown size={16} />
            </span>
          </summary>
          <div className="settings-fields">
            <label className="mono-check">
              <input
                type="checkbox"
                checked={!!v.mute}
                onChange={(e) => {
                  haptic.tap();
                  update({ mute: e.target.checked });
                }}
              />
              Remove audio
            </label>
            {!v.mute && (
              <>
                {slider("volume", "Volume", 100)}
                <Choice
                  name="Audio bitrate"
                  value={v.audioKbps}
                  items={[["", "Automatic"], ...numberItems([32, 64, 96, 128, 160, 192], " kbps")]}
                  change={(n) => update({ audioKbps: +n || undefined })}
                />
              </>
            )}
          </div>
        </details>
      )}
    </>
  );
}
