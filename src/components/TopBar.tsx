import { FileText, Image as ImageIcon, Plus, X, LayoutList, Frame } from "lucide-react";
import type { Doc } from "../lib/types";
import { bytes } from "../lib/format";

interface Props {
  docs: Doc[];
  activeId: string | null;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  onAdd: () => void;
  view: "bench" | "all";
  setView: (v: "bench" | "all") => void;
  totalSize: number;
}

export function TopBar({ docs, activeId, onSelect, onClose, onAdd, view, setView, totalSize }: Props) {
  return (
    <header className="flex h-[52px] shrink-0 items-center gap-4 border-b border-line px-5">
      <div className="flex shrink-0 items-center gap-2">
        <svg width="15" height="15" viewBox="0 0 16 16" className="text-ink-2" aria-hidden>
          <rect x="3.5" y="3.5" width="9" height="9" fill="none" stroke="currentColor" strokeWidth="1.5" />
          <path d="M8 0.5v2.5M8 13v2.5M0.5 8H3M13 8h2.5" stroke="currentColor" strokeWidth="1.5" />
        </svg>
        <span className="text-[14px] font-medium text-ink">filesmith</span>
      </div>

      {docs.length > 0 && (
        <>
          <div className="h-4 w-px shrink-0 bg-line" />
          <nav className="scroll-thin -mx-1 flex min-w-0 flex-1 items-center gap-0.5 overflow-x-auto px-1">
            {docs.map((d) => (
              <div
                key={d.id}
                className={`group flex h-7 shrink-0 items-center gap-2 rounded-[6px] pl-3 pr-2 transition-colors duration-150 ${
                  d.id === activeId && view === "bench" ? "bg-raise text-ink" : "text-ink-3 hover:bg-raise/60 hover:text-ink-2"
                }`}
              >
                <button onClick={() => onSelect(d.id)} className="flex max-w-[168px] items-center gap-1.5">
                  {d.kind === "pdf" ? (
                    <FileText size={14} strokeWidth={1.5} className="shrink-0" />
                  ) : (
                    <ImageIcon size={14} strokeWidth={1.5} className="shrink-0" />
                  )}
                  <span className="truncate text-[14px]">{d.name}</span>
                </button>
                <button
                  onClick={() => onClose(d.id)}
                  className="rounded-[3px] p-0.5 opacity-0 transition-opacity duration-150 hover:text-ink group-hover:opacity-100"
                  aria-label={`Close ${d.name}`}
                >
                  <X size={14} strokeWidth={1.5} />
                </button>
              </div>
            ))}
            <button
              onClick={onAdd}
              className="ml-0.5 flex size-7 shrink-0 items-center justify-center rounded-[6px] text-ink-3 transition-colors duration-150 hover:bg-raise hover:text-ink"
              aria-label="Add file"
            >
              <Plus size={14} strokeWidth={1.5} />
            </button>
          </nav>

          <div className="flex shrink-0 items-center gap-3">
            <span className="num hidden text-[12px] text-ink-3 lg:block">{bytes(totalSize)} on the bench</span>
            <div className="flex items-center gap-0.5 rounded-[6px] border border-line p-0.5">
              <Toggle active={view === "bench"} onClick={() => setView("bench")} title="Single file">
                <Frame size={14} strokeWidth={1.5} />
              </Toggle>
              <Toggle active={view === "all"} onClick={() => setView("all")} title="All files">
                <LayoutList size={14} strokeWidth={1.5} />
              </Toggle>
            </div>
          </div>
        </>
      )}
    </header>
  );
}

function Toggle({
  active,
  onClick,
  title,
  children,
}: {
  active: boolean;
  onClick: () => void;
  title: string;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      title={title}
      className={`flex size-6 items-center justify-center rounded-[4px] transition-colors duration-150 ${
        active ? "bg-raise text-ink" : "text-ink-3 hover:text-ink-2"
      }`}
    >
      {children}
    </button>
  );
}
