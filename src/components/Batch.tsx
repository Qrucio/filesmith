import { ChevronDown, FileText, Plus } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Doc, Settings } from "../lib/types";
import { bytes, deltaPct, formatLabel, parseSize, splitBytes } from "../lib/format";
import { verdictLabel } from "../lib/image";
import { CEILINGS } from "../state/useWorkbench";
import { Dot } from "./Bits";

interface Props {
  docs: Doc[];
  activeId: string | null;
  baseline: Settings;
  onAll: (patch: Partial<Settings>) => void;
  onSelect: (id: string) => void;
  onSaveAll: () => void;
  onAdd: () => void;
}

const COLS = "grid-cols-[32px_minmax(0,1fr)_96px_96px_64px_120px]";

export function Batch({ docs, activeId, baseline, onAll, onSelect, onSaveAll, onAdd }: Props) {
  const measured = docs.filter((d) => d.measure?.state === "measured" || d.measure?.state === "exempt").length;
  const totalIn = docs.reduce((n, d) => n + d.size, 0);
  const totalOut = docs.reduce((n, d) => n + (d.measure?.bytes ?? d.size), 0);
  const blocked = docs.filter((d) => d.measure?.state === "blocked").length;
  const out = splitBytes(totalOut);

  return (
    <div className="scroll-thin min-h-0 flex-1 overflow-y-auto">
      <div className="flex min-h-full flex-col">
        <div
          className={`sticky top-0 z-10 grid h-9 shrink-0 items-center gap-3 border-b border-line bg-paper px-6 ${COLS}`}
        >
          <span className="tag">#</span>
          <span className="tag">file</span>
          <span className="tag text-right">in</span>
          <span className="tag text-right">out</span>
          <span className="tag text-right">change</span>
          <span className="tag pl-2">verdict</span>
        </div>

        {docs.map((d, i) => {
          const m = d.measure;
          const measuring = !m || m.state === "estimating" || m.state === "idle";
          const size = m?.bytes ?? d.size;
          const delta = deltaPct(d.size, size);
          const tone =
            m?.verdict === "indistinguishable"
              ? "good"
              : m?.verdict === "softened"
                ? "warn"
                : m?.verdict === "artifacted"
                  ? "bad"
                  : "idle";
          const thumb = d.kind === "pdf" ? d.thumb : d.measure?.url ?? d.url;
          return (
            <button
              key={d.id}
              onClick={() => onSelect(d.id)}
              className={`grid h-14 w-full shrink-0 items-center gap-3 border-b border-line/60 px-6 text-left transition-colors duration-150 ${COLS} ${
                d.id === activeId ? "bg-raise" : "hover:bg-raise/50"
              }`}
            >
              <span className="num text-[10px] text-ink-3">{String(i + 1).padStart(2, "0")}</span>
              <span className="flex min-w-0 items-center gap-2.5">
                <span className="relative block h-7 w-10 shrink-0 overflow-hidden rounded-[2px] border border-line bg-bench">
                  {thumb ? (
                    <img src={thumb} alt="" draggable={false} className="h-full w-full object-cover opacity-85" />
                  ) : d.kind === "pdf" ? (
                    <FileText
                      size={14}
                      strokeWidth={1.5}
                      className="absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 text-ink-3"
                    />
                  ) : null}
                </span>
                <span className="truncate text-[14px] text-ink">{d.name}</span>
              </span>
              <span className="num text-right text-[12px] text-ink-3">{bytes(d.size)}</span>
              <span className="num text-right text-[12px] text-ink">{measuring ? "···" : bytes(size)}</span>
              <span
                className="num text-right text-[12px]"
                style={{ color: delta < 0 ? "var(--color-good)" : "var(--color-ink-3)" }}
              >
                {measuring || delta === 0 ? "" : `${delta}%`}
              </span>
              <span className="flex items-center gap-1.5 pl-2">
                {d.measure?.state === "blocked" ? (
                  <span className="text-[12px] whitespace-nowrap text-bad">over limit</span>
                ) : (
                  <>
                    <Dot tone={tone} />
                    <span className="truncate text-[12px] text-ink-2">
                      {measuring ? "measuring" : verdictLabel(m!.verdict)}
                    </span>
                  </>
                )}
              </span>
            </button>
          );
        })}

        {/* one constraint for the whole bench, and the sum it produces */}
        <div className="shrink-0 border-b border-line px-6 py-4">
          <div className="flex flex-wrap items-center gap-x-10 gap-y-4">
            <div className="min-w-[210px]">
              <p className="tag">applies to {docs.length} files</p>
              <div className="mt-2">
                <SharedConstraint baseline={baseline} onAll={onAll} />
              </div>
            </div>

            <div className="flex items-baseline gap-2">
              <span className="num text-[24px] leading-none tracking-[-0.03em] text-ink">{out.value}</span>
              <span className="num text-[12px] text-ink-3">{out.unit} total</span>
            </div>

            <div className="num text-[12px] leading-[1.6] text-ink-3">
              <div className="text-good">{deltaPct(totalIn, totalOut)}% smaller</div>
              <div>
                from {bytes(totalIn)} across {docs.length} files
              </div>
            </div>

            <div className="ml-auto flex items-center gap-5">
              <div className="num text-right text-[12px] leading-[1.6] text-ink-3">
                <div>
                  measured {measured} of {docs.length}
                </div>
                <div className={blocked > 0 ? "text-bad" : measured === docs.length ? "text-good" : ""}>
                  {blocked > 0
                    ? `${blocked} over the limit`
                    : measured === docs.length
                      ? "all inside"
                      : "checking"}
                </div>
              </div>
              <button
                onClick={onSaveAll}
                className="flex h-9 items-center rounded-[6px] bg-ink px-4 text-[14px] font-medium text-paper transition-colors duration-150 hover:bg-white"
              >
                Save all {docs.length}
              </button>
            </div>
          </div>
        </div>

        <div className="shrink-0 px-6 pb-5 pt-5">
          <div className="flex items-baseline justify-between">
            <p className="tag">what comes out</p>
            <span className="num text-[12px] text-ink-3">
              {docs.length} files · {bytes(totalOut)}
            </span>
          </div>
          <div className="mt-2 grid grid-cols-[repeat(auto-fit,minmax(208px,1fr))] gap-2">
            {docs.map((d) => {
              const measuring = !d.measure || d.measure.state === "estimating" || d.measure.state === "idle";
              const src = d.kind === "pdf" ? d.thumb : d.measure?.url ?? d.url;
              return (
                <button key={d.id} onClick={() => onSelect(d.id)} className="group text-left">
                  <div className="relative aspect-[16/10] overflow-hidden rounded-[4px] border border-line bg-bench">
                    {src ? (
                      <img
                        src={src}
                        alt=""
                        draggable={false}
                        className="h-full w-full object-cover opacity-90 transition-opacity duration-150 group-hover:opacity-100"
                      />
                    ) : null}
                    {measuring && (
                      <div className="absolute inset-0 flex items-center justify-center bg-paper/40">
                        <span className="num text-[12px] text-ink-2">···</span>
                      </div>
                    )}
                    <span className="num absolute left-1.5 top-1.5 rounded-[3px] bg-paper/75 px-1 py-0.5 text-[10px] text-ink-2">
                      {d.kind === "pdf" ? "pdf" : d.settings.format}
                    </span>
                    <span className="num absolute bottom-1.5 right-1.5 rounded-[3px] bg-paper/80 px-1 py-0.5 text-[10px] text-ink">
                      {measuring ? "···" : bytes(d.measure?.bytes ?? d.size)}
                    </span>
                  </div>
                  <div className="mt-1.5">
                    <span className="block truncate text-[12px] text-ink-2">{d.name}</span>
                  </div>
                </button>
              );
            })}
          </div>
        </div>

        {/* the bench keeps taking files, so the rest of the page is a target */}
        <div className="flex min-h-[150px] flex-1 px-6 pb-6">
          <button
            onClick={onAdd}
            className="group flex w-full flex-1 flex-col items-center justify-center gap-2 rounded-[4px] border border-dashed border-line-strong/60 text-ink-3 transition-colors duration-150 hover:border-line-strong hover:text-ink-2"
          >
            <Plus size={14} strokeWidth={1.5} />
            <span className="text-[14px] text-ink-2">Drop more files</span>
            <span className="num text-[12px]">PNG · JPEG · WebP · AVIF · PDF</span>
          </button>
        </div>
      </div>
    </div>
  );
}

function SharedConstraint({ baseline, onAll }: { baseline: Settings; onAll: (p: Partial<Settings>) => void }) {
  const [menu, setMenu] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const ref = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) ref.current?.select();
  }, [editing]);

  const commit = () => {
    const parsed = parseSize(draft);
    if (parsed && parsed > 0) onAll({ ceiling: parsed });
    setEditing(false);
  };

  return (
    <div className="relative">
      <div className="flex flex-wrap items-baseline gap-x-2 text-[14px] text-ink-2">
        <span>keep under</span>
        {editing ? (
          <input
            ref={ref}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commit}
            onKeyDown={(e) => {
              if (e.key === "Enter") commit();
              if (e.key === "Escape") setEditing(false);
            }}
            className="num w-[84px] rounded-[4px] border border-line-strong bg-raise px-1.5 py-0.5 text-[12px] text-ink outline-none"
            placeholder="2 MB"
          />
        ) : (
          <button
            onClick={() => {
              setDraft(
                baseline.ceiling
                  ? `${splitBytes(baseline.ceiling).value} ${splitBytes(baseline.ceiling).unit}`
                  : "",
              );
              setEditing(true);
            }}
            className="num inline-flex items-baseline rounded-[4px] border-b border-dashed border-line-strong pb-0.5 text-[12px] text-ink transition-colors duration-150 hover:border-accent hover:text-accent"
          >
            {baseline.ceiling ? bytes(baseline.ceiling) : "no limit"}
          </button>
        )}
        <button onClick={() => setMenu((v) => !v)} className="p-0.5 text-ink-3 hover:text-ink-2" aria-label="Common limits">
          <ChevronDown size={14} strokeWidth={1.5} />
        </button>
      </div>
      <p className="mt-2 text-[12px] text-ink-3">
        {formatLabel(baseline.format)} · {baseline.maxEdge ? `${baseline.maxEdge} px` : "native size"} · metadata{" "}
        {baseline.stripMeta ? "stripped" : "kept"}
      </p>

      {menu && (
        <div className="enter absolute left-0 top-7 z-20 w-[248px] rounded-[8px] border border-line-strong bg-raise p-1 shadow-[0_16px_50px_rgba(0,0,0,0.6)]">
          {CEILINGS.map((c) => (
            <button
              key={c.label}
              onClick={() => {
                onAll({ ceiling: c.bytes });
                setMenu(false);
              }}
              className="flex w-full items-center gap-2 rounded-[4px] px-2 py-1.5 text-left transition-colors duration-150 hover:bg-panel"
            >
              <span className="num w-12 text-[12px] text-ink">{c.label}</span>
              <span className="text-[10px] text-ink-3">{c.note}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
