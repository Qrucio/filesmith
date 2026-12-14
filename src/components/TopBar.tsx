import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  AudioLines,
  Film,
  ChevronLeft,
  ChevronRight,
  CircleAlert,
  FileText,
  Image,
  Keyboard,
  LayoutList,
  Moon,
  Plus,
  Sun,
  X,
} from "lucide-react";
import type { Doc } from "../lib/types";
import { haptic } from "../lib/haptics";

interface Props {
  docs: Doc[];
  active?: Doc;
  batch: boolean;
  onAll: () => void;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onClose: (id: string) => void;
  light: boolean;
  toggleLight: () => void;
  onHelp: () => void;
}

type TabsProps = Pick<Props, "docs" | "onSelect" | "onAll" | "onClose"> & { current?: string };

function FileTabs({ docs, current, onSelect, onAll, onClose }: TabsProps) {
  const rail = useRef<HTMLDivElement>(null);
  const [overflow, setOverflow] = useState(false);
  const [edges, setEdges] = useState({ start: true, end: false });

  function trackEdges() {
    const el = rail.current!;
    const start = el.scrollLeft <= 1;
    const end = el.scrollLeft + el.clientWidth >= el.scrollWidth - 1;
    setEdges((prev) => (prev.start === start && prev.end === end ? prev : { start, end }));
  }

  useLayoutEffect(() => {
    const el = rail.current!;
    const resize = () => {
      // Measure against the full container, independent of the scroll buttons.
      setOverflow(el.firstElementChild!.scrollWidth > el.parentElement!.clientWidth + 1);
      const selected = el.querySelector<HTMLElement>(".current");
      if (selected) {
        const left = selected.offsetLeft;
        const right = left + selected.offsetWidth;
        if (left < el.scrollLeft) el.scrollLeft = left;
        else if (right > el.scrollLeft + el.clientWidth) el.scrollLeft = right - el.clientWidth;
      }
      trackEdges();
    };
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(el);
    observer.observe(el.firstElementChild!);
    return () => observer.disconnect();
  }, [current, docs.length, overflow]);

  function scroll(direction: number) {
    const el = rail.current!;
    el.scrollBy({
      left: direction * Math.max(100, el.clientWidth * 0.75),
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
    });
  }

  function navigate(event: KeyboardEvent<HTMLElement>) {
    if (event.altKey || event.metaKey || event.ctrlKey) return;
    const tabs = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("[data-view]"));
    const index = tabs.indexOf(event.target as HTMLButtonElement);
    if (index < 0) return;
    const last = tabs.length - 1;
    const target = {
      ArrowLeft: index === 0 ? last : index - 1,
      ArrowRight: index === last ? 0 : index + 1,
      Home: 0,
      End: last,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    tabs[target].focus({ preventScroll: true });
    tabs[target].click();
  }

  return (
    <nav className="file-tabs" aria-label="Open files" onKeyDown={navigate}>
      <button
        className="batch-tab"
        data-view
        aria-label={`Batch, ${docs.length} files`}
        aria-current={!current ? "page" : undefined}
        tabIndex={current ? -1 : 0}
        onClick={() => {
          haptic.tap();
          onAll();
        }}
        title="Batch view (Esc)"
      >
        <LayoutList size={16} /> Batch <span>{docs.length}</span>
      </button>
      <div className="tab-strip">
        {overflow && (
          <button
            className="tab-scroll"
            aria-label="Scroll tabs left"
            disabled={edges.start}
            onClick={() => {
              haptic.tap();
              scroll(-1);
            }}
          >
            <ChevronLeft />
          </button>
        )}
        <div
          className="tab-rail"
          ref={rail}
          onScroll={trackEdges}
          data-overflow={overflow || undefined}
          data-edge-start={edges.start || undefined}
          data-edge-end={edges.end || undefined}
        >
          <div className="tab-track">
            {docs.map((doc) => {
              const selected = doc.id === current;
              const name = doc.file.name;
              const dot = name.lastIndexOf(".");
              const split = dot > 0 && name.length - dot <= 6;
              return (
                <div className={`file-tab${selected ? " current" : ""}`} key={doc.id}>
                  <button
                    className="tab-open"
                    data-view
                    aria-label={name}
                    title={name}
                    aria-current={selected ? "page" : undefined}
                    tabIndex={selected ? 0 : -1}
                    onClick={() => {
                      haptic.tap();
                      onSelect(doc.id);
                    }}
                  >
                    {doc.error ? (
                      <CircleAlert className="bad" />
                    ) : doc.kind === "video" ? (
                      <Film />
                    ) : doc.kind === "audio" ? (
                      <AudioLines />
                    ) : doc.info?.thumb ? (
                      <img src={doc.info.thumb} alt="" />
                    ) : doc.kind === "pdf" ? (
                      <FileText />
                    ) : (
                      <Image />
                    )}
                    <span className="tab-name">
                      <span className="truncate">{split ? name.slice(0, dot) : name}</span>
                      {split && name.slice(dot)}
                    </span>
                  </button>
                  <button
                    className="tab-close"
                    tabIndex={selected ? 0 : -1}
                    aria-label={`Close ${name}`}
                    title={`Close ${name}`}
                    onClick={() => {
                      haptic.tap();
                      onClose(doc.id);
                    }}
                  >
                    <X size={14} />
                  </button>
                </div>
              );
            })}
          </div>
        </div>
        {overflow && (
          <button
            className="tab-scroll"
            aria-label="Scroll tabs right"
            disabled={edges.end}
            onClick={() => {
              haptic.tap();
              scroll(1);
            }}
          >
            <ChevronRight />
          </button>
        )}
      </div>
    </nav>
  );
}

export function TopBar({
  active,
  docs,
  batch,
  onAll,
  onSelect,
  onAdd,
  onClose,
  light,
  toggleLight,
  onHelp,
}: Props) {
  return (
    <header className={active ? (docs.length > 1 ? "working multi" : "working") : ""}>
      <div className="brand">
        <img src="/favicon.svg" alt="" width="30" height="30" />
        <span>filesmith</span>
      </div>
      {active &&
        (docs.length > 1 ? (
          <FileTabs
            docs={docs}
            current={batch ? undefined : active.id}
            onSelect={onSelect}
            onAll={onAll}
            onClose={onClose}
          />
        ) : (
          <div className="file-nav">
            <strong className="truncate" title={active.file.name}>
              {active.file.name}
            </strong>
            <button
              className="icon"
              aria-label="Close file"
              title="Close file"
              onClick={() => {
                haptic.tap();
                onClose(active.id);
              }}
            >
              <X />
            </button>
          </div>
        ))}
      <nav aria-label="Tools">
        {active && (
          <button
            onClick={() => {
              haptic.tap();
              onAdd();
            }}
            className="secondary add"
          >
            <Plus />
            Add files
          </button>
        )}
        <button
          className="quiet help"
          onClick={() => {
            haptic.tap();
            onHelp();
          }}
          title="Keyboard shortcuts (?)"
          aria-label="Keyboard shortcuts"
        >
          <Keyboard size={19} />
          {!active && <span>Shortcuts</span>}
        </button>
        <span className="divider" />
        <button
          className="icon"
          onClick={() => {
            haptic.tap();
            toggleLight();
          }}
          title={light ? "Use dark theme" : "Use light theme"}
          aria-label={light ? "Use dark theme" : "Use light theme"}
        >
          {light ? <Moon size={18} /> : <Sun size={19} />}
        </button>
      </nav>
    </header>
  );
}
