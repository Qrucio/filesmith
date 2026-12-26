import { useEffect, useLayoutEffect, useMemo, useRef, type Dispatch, type SetStateAction, type CSSProperties, type KeyboardEvent } from "react";
import type { PdfEdit, PdfRect } from "../lib/pdf-edits";
import { haptic } from "../lib/haptics";
import type { PageMetrics } from "./PdfPage";

interface Props {
  previews: Record<number, string>;
  setVisible: Dispatch<SetStateAction<Set<number>>>;
  count: number;
  current: number;
  ratio: number;
  metrics: Record<number, PageMetrics>;
  edits: PdfEdit[];
  showUnbakedEdits: boolean;
  onSelect: (page: number) => void;
}

function positioned(r: PdfRect): CSSProperties {
  return { left: r.x * 100 + "%", top: r.y * 100 + "%", width: r.w * 100 + "%", height: r.h * 100 + "%" };
}

export function PdfThumbs({
  previews,
  setVisible,
  count,
  current,
  ratio,
  metrics,
  edits,
  showUnbakedEdits,
  onSelect,
}: Props) {
  const containerRef = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      (entries) => {
        setVisible((old) => {
          const next = new Set(old);
          let changed = false;
          for (const entry of entries) {
            const n = Number((entry.target as HTMLElement).dataset.thumb);
            if (!n) continue;
            if (entry.isIntersecting) {
              if (!next.has(n)) {
                next.add(n);
                changed = true;
              }
            } else if (next.has(n)) {
              next.delete(n);
              changed = true;
            }
          }
          return changed ? next : old;
        });
      },
      { root: el, rootMargin: "320px 0px" },
    );
    for (const child of el.querySelectorAll<HTMLElement>("[data-thumb]")) {
      observer.observe(child);
    }
    return () => observer.disconnect();
  }, [count, setVisible]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const btn = container.querySelector<HTMLElement>(`[data-thumb="${current}"]`);
    if (!btn) return;
    const pad = 12;
    const top = btn.offsetTop - pad;
    const bottom = btn.offsetTop + btn.offsetHeight + pad;
    if (top < container.scrollTop) {
      container.scrollTop = Math.max(0, top);
    } else if (bottom > container.scrollTop + container.clientHeight) {
      container.scrollTop = bottom - container.clientHeight;
    }
  }, [current]);

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (e.altKey || e.metaKey || e.ctrlKey) return;
    const next = {
      ArrowUp: Math.max(1, current - 1),
      ArrowDown: Math.min(count, current + 1),
      Home: 1,
      End: count,
    }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    if (next !== current) onSelect(next);
    containerRef.current?.querySelector<HTMLButtonElement>(`[data-thumb="${next}"]`)?.focus();
  }

  const editsByPage = useMemo(() => {
    if (!showUnbakedEdits || !edits.length) return undefined;
    const map = new Map<number, PdfEdit[]>();
    for (const edit of edits) {
      if (edit.type === "field") continue;
      const list = map.get(edit.page);
      if (list) list.push(edit);
      else map.set(edit.page, [edit]);
    }
    return map;
  }, [edits, showUnbakedEdits]);

  return (
    <nav className="pdf-thumbs" ref={containerRef} aria-label="Page thumbnails" onKeyDown={onKeyDown}>
      {Array.from({ length: count }, (_, i) => {
        const n = i + 1;
        const url = previews[n];
        const pageRatio = metrics[n]?.ratio ?? ratio;
        const pageWidth = metrics[n]?.width ?? 612;
        const pageEdits = editsByPage?.get(n) ?? [];
        return (
          <button
            key={n}
            type="button"
            className="pdf-thumb"
            data-thumb={n}
            tabIndex={n === current ? 0 : -1}
            aria-label={`Page ${n}`}
            aria-current={n === current ? "page" : undefined}
            onClick={() => {
              haptic.tap();
              onSelect(n);
            }}
          >
            <span className="pdf-thumb-frame" style={{ aspectRatio: String(1 / pageRatio) }}>
              {url ? (
                <img src={url} alt="" draggable={false} decoding="async" />
              ) : (
                <span className="pdf-thumb-placeholder" aria-hidden="true" />
              )}
              {pageEdits.map((edit, idx) =>
                edit.type === "redact" ? (
                  <span key={idx} className="pdf-blackout" style={positioned(edit)} />
                ) : edit.type === "text" || edit.type === "replace" ? (
                  <span
                    key={idx}
                    className="pdf-thumb-text"
                    style={{
                      ...positioned(edit),
                      color: edit.color,
                      fontSize: (edit.size / pageWidth) * 100 + "cqw",
                      background: edit.type === "replace" ? "white" : "transparent",
                    }}
                  >
                    {edit.text}
                  </span>
                ) : null,
              )}
            </span>
            <span className="pdf-thumb-label">{n}</span>
          </button>
        );
      })}
    </nav>
  );
}
