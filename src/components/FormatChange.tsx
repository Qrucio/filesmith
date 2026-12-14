import { autoFormatChange, outputFormat, sourceLabel } from "../lib/conversion";
import { formatLabel } from "../lib/format";
import { haptic } from "../lib/haptics";
import type { Doc, Preferences } from "../lib/types";

export function FormatChange({ doc, onChange }: { doc: Doc; onChange: (prefs: Preferences) => void }) {
  const source = autoFormatChange(doc);
  if (!source) return null;
  if (doc.kind === "video") {
    return (
      <div className="format-change">
        <span className="warning">Auto switched to WebM to fit the limit</span>
        <button
          className="quiet"
          onClick={() => {
            haptic.tap();
            onChange({
              ...doc.preferences,
              video: { ...doc.preferences.video, format: "mp4", codec: undefined },
            });
          }}
        >
          Use MP4
        </button>
      </div>
    );
  }
  if (doc.kind !== "image" || source === "mp4") return null;
  return (
    <div className="format-change">
      <span className="warning">
        Auto changed {sourceLabel(doc)} → {formatLabel(outputFormat(doc))}
      </span>
      <button
        className="quiet"
        onClick={() => {
          haptic.tap();
          onChange({ ...doc.preferences, format: source });
        }}
      >
        Keep {sourceLabel(doc)}
      </button>
    </div>
  );
}
