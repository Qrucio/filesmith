import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { flushSync } from "react-dom";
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
  SquarePen,
  Sun,
  X,
} from "lucide-react";
import { outputName } from "../lib/conversion";
import type { Doc } from "../lib/types";
import { haptic } from "../lib/haptics";
import { RenameInput } from "./Instrument";

interface Props {
  docs: Doc[];
  active?: Doc;
  writing?: { id: string; name: string; close: () => void; onRename: (title: string) => void };
  batch: boolean;
  onAll: () => void;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onWrite: () => void;
  onRename: (id: string, stem: string) => void;
  onClose: (id: string) => void;
  light: boolean;
  toggleLight: () => void;
  onHelp: () => void;
}

function tabName(doc: Doc) {
  return doc.stem?.trim() ? outputName(doc) : doc.file.name;
}

function TabIcon({ doc }: { doc: Doc }) {
  if (doc.error) return <CircleAlert className="bad" />;
  if (doc.kind === "video") return <Film />;
  if (doc.kind === "audio") return <AudioLines />;
  if (doc.info?.thumb) return <img src={doc.info.thumb} alt="" />;
  if (doc.kind === "pdf") return <FileText />;
  return <Image />;
}

type TabsProps = Pick<Props, "docs" | "onSelect" | "onAll" | "onRename" | "onClose"> & { current?: string };

function FileTabs({ docs, current, onSelect, onAll, onRename, onClose }: TabsProps) {
  const rail = useRef<HTMLDivElement>(null);
  const [overflow, setOverflow] = useState(false);
  const [edges, setEdges] = useState({ start: true, end: false });
  const [editingId, setEditingId] = useState<string | null>(null);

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
              const name = tabName(doc);
              const dot = name.lastIndexOf(".");
              const split = dot > 0 && name.length - dot <= 6;
              const editing = editingId === doc.id;
              return (
                <div className={`file-tab${selected ? " current" : ""}${editing ? " editing" : ""}`} key={doc.id}>
                  {editing ? (
                    <>
                      <TabIcon doc={doc} />
                      <RenameInput
                        name={name}
                        ariaLabel="Tab filename"
                        className="rename tab-rename"
                        onChange={(stem) => onRename(doc.id, stem)}
                        onDone={() => setEditingId(null)}
                      />
                    </>
                  ) : (
                    <>
                      <button
                        className="tab-open"
                        data-view
                        aria-label={name}
                        title={`${name} · Double-click to rename`}
                        aria-current={selected ? "page" : undefined}
                        tabIndex={selected ? 0 : -1}
                        onClick={() => {
                          haptic.tap();
                          onSelect(doc.id);
                        }}
                        onDoubleClick={() => setEditingId(doc.id)}
                      >
                        <TabIcon doc={doc} />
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
                    </>
                  )}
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
  writing,
  docs,
  batch,
  onAll,
  onSelect,
  onAdd,
  onWrite,
  onRename,
  onClose,
  light,
  toggleLight,
  onHelp,
}: Props) {
  const name = writing?.name ?? (active ? tabName(active) : undefined);
  const working = !!(writing || active);
  const multi = !writing && docs.length > 1;
  const editKey = writing ? `writing:${writing.id}` : active ? `doc:${active.id}` : null;
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const themeRef = useRef<HTMLButtonElement>(null);

  async function handleThemeToggle() {
    const button = themeRef.current;
    if (
      !button ||
      typeof document.startViewTransition !== "function" ||
      matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      toggleLight();
      return;
    }
    const { top, left, width, height } = button.getBoundingClientRect();
    const x = left + width / 2;
    const y = top + height / 2;
    const maxRadius = Math.hypot(
      Math.max(x, window.innerWidth - x),
      Math.max(y, window.innerHeight - y),
    );
    let toggled = false;
    try {
      const transition = document.startViewTransition(() => {
        toggled = true;
        flushSync(() => toggleLight());
      });
      await transition.ready;
      document.documentElement.animate(
        {
          clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${maxRadius}px at ${x}px ${y}px)`],
        },
        {
          duration: 420,
          easing: "cubic-bezier(0.23, 1, 0.32, 1)",
          pseudoElement: "::view-transition-new(root)",
        },
      );
    } catch {
      if (!toggled) toggleLight();
    }
  }
  return (
    <header className={working ? (multi ? "working multi" : "working") : ""}>
      <div className="brand">
        <img src="/favicon.svg" alt="" width="30" height="30" />
        <span>filesmith</span>
      </div>
      {working &&
        (multi ? (
          <FileTabs
            docs={docs}
            current={batch ? undefined : active?.id}
            onSelect={onSelect}
            onAll={onAll}
            onRename={onRename}
            onClose={onClose}
          />
        ) : (
          <div className="file-nav">
            {editingKey && editingKey === editKey && name ? (
              <RenameInput
                name={name}
                ariaLabel="Tab filename"
                className="rename tab-rename"
                onChange={(stem) => {
                  if (writing) writing.onRename(stem);
                  else if (active) onRename(active.id, stem);
                }}
                onDone={() => setEditingKey(null)}
              />
            ) : (
              <strong
                className="truncate"
                title={name ? `${name} · Double-click to rename` : undefined}
                onDoubleClick={() => setEditingKey(editKey)}
              >
                {name}
              </strong>
            )}
            <button
              className="icon"
              aria-label="Close file"
              title="Close file"
              onClick={() => {
                haptic.tap();
                if (writing) writing.close();
                else onClose(active!.id);
              }}
            >
              <X />
            </button>
          </div>
        ))}
      <nav aria-label="Tools">
        {working && (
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
        {active && !writing && (
          <button
            className="icon"
            onClick={() => {
              haptic.tap();
              onWrite();
            }}
            title="Text editor"
            aria-label="Text editor"
          >
            <SquarePen size={18} />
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
          {!working && <span>Shortcuts</span>}
        </button>
        <span className="divider" />
        <button
          ref={themeRef}
          className="icon theme-toggle"
          onClick={() => void handleThemeToggle()}
          title={light ? "Use dark theme" : "Use light theme"}
          aria-label={light ? "Use dark theme" : "Use light theme"}
        >
          {light ? <Moon key="moon" size={18} /> : <Sun key="sun" size={18} />}
        </button>
      </nav>
    </header>
  );
}
