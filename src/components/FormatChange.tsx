import { autoFormatChange, outputFormat, sourceLabel } from "../lib/conversion";
import { formatLabel } from "../lib/format";
import { haptic } from "../lib/haptics";
import type { Doc, Preferences } from "../lib/types";

export function FormatChange({ doc, onChange }: { doc: Doc; onChange: (prefs: Preferences) => void }) {
  const source = autoFormatChange(doc);
  if (!source) return null;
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
