import { useState, useLayoutEffect, type RefObject } from "react";
import type { TextSettings } from "../../lib/text";
import { paper } from "../../lib/text-layout";

const themeKey = "filesmith.paper";
export type PaperTone = "white" | "dark";
export function usePaperTone() {
  const [tone, setTone] = useState<PaperTone>(() => {
    try {
      return localStorage.getItem(themeKey) === "dark" ? "dark" : "white";
    } catch {
      return "white";
    }
  });
  function change(next: PaperTone) {
    setTone(next);
    try {
      localStorage.setItem(themeKey, next);
    } catch {
      /* Session only. */
    }
  }
  return { tone, change };
}

export function useWordZoom(scroll: RefObject<HTMLDivElement | null>, settings: TextSettings) {
  const [fit, setFit] = useState(100);
  const [manual, setManual] = useState<number | null>(null);
  const enabled = settings.format === "docx";
  const width = paper[settings.page].width / 15;
  useLayoutEffect(() => {
    const pane = scroll.current;
    if (!enabled || !pane) return;
    const measure = () => {
      if (pane.clientWidth)
        setFit(Math.max(1, Math.min(100, Math.floor(((pane.clientWidth - 8) * 100) / width))));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(pane);
    measure();
    return () => observer.disconnect();
  }, [scroll, enabled, width]);
  return { fit, percent: manual ?? fit, set: setManual };
}
