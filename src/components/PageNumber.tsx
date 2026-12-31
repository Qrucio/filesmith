import { useRef, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { haptic } from "../lib/haptics";

export function PageNumber({ current, count, jump }: { current: number; count: number; jump: (n: number) => void }) {
  const [draft, setDraft] = useState<string>();

  const cancel = useRef(false);
  function commit() {
    if (cancel.current) {
      cancel.current = false;
      setDraft(undefined);
      return;
    }
    if (draft === undefined) return;
    const trimmed = draft.trim();
    const parsed = Number(trimmed);
    if (trimmed !== "" && Number.isInteger(parsed)) {
      const target = Math.max(1, Math.min(count, parsed));
      if (target !== current) jump(target);
    }
    setDraft(undefined);
  }

  return (
    <div className="pdf-paging">
      <button
        className="icon"
        aria-label="Previous page"
        title="Previous page"
        disabled={current === 1}
        onClick={() => {
          haptic.tap();
          jump(current - 1);
        }}
      >
        <ChevronLeft size={16} />
      </button>
      <label className="pdf-page-counter" title="Go to page">
        <input
          aria-label="Go to page"
          inputMode="numeric"
          value={draft ?? String(current)}
          style={{ width: `${Math.max(2, String(count).length + 0.6)}ch` }}
          onFocus={(e) => {
            setDraft(String(current));
            e.target.select();
          }}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.stopPropagation();
              cancel.current = true;
              e.currentTarget.blur();
            } else if (e.key === "Enter") {
              e.preventDefault();
              e.stopPropagation();
              e.currentTarget.blur();
            }
          }}
        />
        <span className="pdf-page-total">/ {count}</span>
      </label>
      <button
        className="icon"
        aria-label="Next page"
        title="Next page"
        disabled={current === count}
        onClick={() => {
          haptic.tap();
          jump(current + 1);
        }}
      >
        <ChevronRight size={16} />
      </button>
    </div>
  );
}
