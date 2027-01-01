import { useEffect, useRef, type KeyboardEvent } from "react";
import type { PageMetrics } from "../components/PdfPage";

interface Props {
  count: number;
  current: number;
  ratio: number;
  rotation: number;
  metrics: Record<number, PageMetrics>;
  previews: Record<number, string>;
  annotatedPages: Set<number>;
  onSelect: (page: number) => void;
  onClose: () => void;
  setRail: (pages: Set<number>) => void;
}

export function GridView({
  count,
  current,
  ratio,
  rotation,
  metrics,
  previews,
  annotatedPages,
  onSelect,
  onClose,
  setRail,
}: Props) {
  const gridRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = gridRef.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      (entries) => {
        const next = new Set<number>();
        for (const card of el.querySelectorAll<HTMLElement>("[data-grid-page]")) {
          const rect = card.getBoundingClientRect();
          const root = el.getBoundingClientRect();
          if (rect.bottom >= root.top - 320 && rect.top <= root.bottom + 320) {
            next.add(Number(card.dataset.gridPage));
          }
        }
        if (entries.length) setRail(next);
      },
      { root: el, rootMargin: "320px 0px" },
    );
    for (const card of el.querySelectorAll<HTMLElement>("[data-grid-page]")) {
      observer.observe(card);
    }
    el.querySelector<HTMLButtonElement>(`[data-grid-page="${current}"]`)?.focus({ preventScroll: false });
    return () => observer.disconnect();
  }, [count, current, setRail]);

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    const target = e.target instanceof HTMLElement ? e.target.closest<HTMLElement>("[data-grid-page]") : null;
    if (!target) return;
    const idx = Number(target.dataset.gridPage);
    let next: number | undefined;
    if (e.key === "ArrowRight") next = Math.min(count, idx + 1);
    else if (e.key === "ArrowLeft") next = Math.max(1, idx - 1);
    else if (e.key === "Home") next = 1;
    else if (e.key === "End") next = count;
    if (next !== undefined) {
      e.preventDefault();
      gridRef.current?.querySelector<HTMLButtonElement>(`[data-grid-page="${next}"]`)?.focus();
    }
  }

  return (
    <div
      className="reader-grid"
      ref={gridRef}
      role="region"
      aria-label="Page grid"
      onKeyDown={onKeyDown}
    >
      <div className="reader-grid-inner">
        {Array.from({ length: count }, (_, i) => {
          const n = i + 1;
          const m = metrics[n];
          const baseRatio = m?.ratio ?? ratio;
          const displayRatio = rotation % 2 === 1 ? 1 / baseRatio : baseRatio;
          const url = previews[n];
          const hasAnnot = annotatedPages.has(n);
          return (
            <button
              key={n}
              type="button"
              className="reader-grid-card"
              data-grid-page={n}
              aria-current={n === current ? "page" : undefined}
              aria-label={`Go to page ${n}${hasAnnot ? ", annotated" : ""}`}
              onClick={() => onSelect(n)}
            >
              <span className="reader-grid-frame" style={{ aspectRatio: String(1 / displayRatio) }}>
                {url ? (
                  <img
                    src={url}
                    alt=""
                    draggable={false}
                    style={rotation ? { transform: `rotate(${rotation * 90}deg)` } : undefined}
                  />
                ) : (
                  <span className="pdf-thumb-placeholder" aria-hidden="true" />
                )}
              </span>
              <span className="reader-grid-label">
                {n}
                {hasAnnot && <span className="pdf-thumb-dot" aria-hidden="true" />}
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
