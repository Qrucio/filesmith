import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { EditorContent, type Editor } from "@tiptap/react";
import type { PaperTone } from "./useWordView";
import type { TextSettings } from "../../lib/text";
import { blockSize, pageMargin, paper } from "../../lib/text-layout";
import "@fontsource/carlito/latin-400.css";
import "@fontsource/carlito/latin-400-italic.css";
import "@fontsource/carlito/latin-700.css";
import "@fontsource/carlito/latin-700-italic.css";

const gap = 18;
interface Props {
  editor: Editor;
  settings: TextSettings;
  percent: number;
  tone: PaperTone;
  onPages?: (count: number) => void;
}

export function WordPages({ editor, settings, percent, tone, onPages }: Props) {
  const enabled = settings.format === "docx";
  const [pages, setPages] = useState(1);
  const stack = useRef<HTMLDivElement>(null);
  const width = paper[settings.page].width / 15;
  const height = paper[settings.page].height / 15;
  const margin = pageMargin(settings) * 96;
  const pitch = height + gap;
  const scale = percent / 100;
  const total = pages * pitch - gap;

  // Measure unscaled content. More sheets introduce two margins and a gutter at each break.
  useLayoutEffect(() => {
    if (!enabled) return;
    const content = stack.current!.querySelector<HTMLElement>(".writing-content")!;
    const measure = () => {
      if (window.matchMedia("print").matches) return;
      const count = Math.max(1, Math.ceil((content.offsetHeight + 2 * margin + gap - 1) / pitch));
      setPages(count);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    measure();
    return () => observer.disconnect();
  }, [enabled, margin, pitch]);

  useEffect(() => {
    if (enabled) onPages?.(pages);
  }, [enabled, pages, onPages]);

  const style = enabled
    ? ({
        "--sheet-width": width + "px",
        "--sheet-height": height + "px",
        "--sheet-inset": margin + "px",
        "--sheet-gap": gap + "px",
        "--sheet-total": total + "px",
        "--sheet-scale": scale,
        "--body-size": settings.size + "pt",
        ...Object.fromEntries(
          [1, 2, 3, 4, 5, 6].map((n) => ["--heading-" + n, blockSize(settings.size, n) + "pt"]),
        ),
      } as CSSProperties)
    : undefined;

  return (
    <div className="page-frame" style={style} data-paper={enabled ? tone : undefined}>
      <div
        className="page-stack"
        ref={stack}
        onClick={(event) => {
          if (enabled && (event.target === stack.current || event.target === editor.view.dom.parentElement))
            editor.commands.focus("end");
        }}
      >
        {enabled && (
          <div className="paper-sheets" aria-hidden="true">
            {Array.from({ length: pages }, (_, index) => (
              <div key={index} className="paper-sheet" />
            ))}
          </div>
        )}
        {/* Floats reserve paper margins across wrapped lines without putting page breaks in ProseMirror. */}
        {enabled &&
          Array.from({ length: pages - 1 }, (_, index) => (
            <div className="page-spacer" aria-hidden="true" key={index} />
          ))}
        <EditorContent key="document" editor={editor} className="writing-content" />
      </div>
    </div>
  );
}
