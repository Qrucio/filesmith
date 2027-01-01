import { rectToDisplay } from "./annot/types";
import type { FindMatch } from "./useFindPdf";
import { useEffect, useRef } from "react";
import { ChevronDown, ChevronUp, LoaderCircle, Search, X } from "lucide-react";

interface Props {
  query: string;
  onQueryChange: (value: string) => void;
  totalMatches: number;
  activeIndex: number;
  searching: boolean;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
}

export function FindBar({
  query,
  onQueryChange,
  totalMatches,
  activeIndex,
  searching,
  onPrev,
  onNext,
  onClose,
}: Props) {
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  return (
    <div className="reader-find-bar" role="search" aria-label="Find in PDF">
      <Search size={14} className="reader-find-icon" aria-hidden="true" />
      <input
        ref={inputRef}
        type="search"
        value={query}
        placeholder="Find in document…"
        aria-label="Find in document"
        onChange={(e) => onQueryChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          } else if (e.key === "Enter") {
            e.preventDefault();
            e.stopPropagation();
            if (e.shiftKey) onPrev();
            else onNext();
          }
        }}
      />
      <span className="reader-find-count" aria-live="polite">
        {searching ? (
          <LoaderCircle className="spin" size={13} aria-label="Searching" />
        ) : query.trim() ? (
          totalMatches > 0 ? `${activeIndex + 1} / ${totalMatches}` : "0 / 0"
        ) : null}
      </span>
      <button type="button" className="icon" aria-label="Previous match" title="Previous match (Shift+Enter)" disabled={!totalMatches} onClick={onPrev}>
        <ChevronUp size={15} />
      </button>
      <button type="button" className="icon" aria-label="Next match" title="Next match (Enter)" disabled={!totalMatches} onClick={onNext}>
        <ChevronDown size={15} />
      </button>
      <button type="button" className="icon" aria-label="Close find" title="Close find (Esc)" onClick={onClose}>
        <X size={15} />
      </button>
    </div>
  );
}

export function FindHits({ hits, active, rotation = 0 }: {
  hits?: FindMatch[];
  active: number;
  rotation?: number;
}) {
  const current = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    current.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active, hits, rotation]);

  if (!hits?.length) return null;
  return (
    <div className="reader-find-layer" aria-hidden="true">
      {hits.map(({ rect, matchIndex }) => {
        const r = rectToDisplay(rect, rotation);
        const selected = matchIndex === active;
        return (
          <span key={matchIndex} ref={selected ? current : undefined}
            className={selected ? "reader-find-hit active" : "reader-find-hit"}
            style={{ left: `${r.x * 100}%`, top: `${r.y * 100}%`, width: `${r.w * 100}%`, height: `${r.h * 100}%` }}
          />
        );
      })}
    </div>
  );
}
