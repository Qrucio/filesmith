import { ArrowRight, Command, FileText, Image as ImageIcon } from "lucide-react";
import { Dot, Keycap } from "./Bits";

interface Sample {
  label: string;
  file: string;
  note: string;
  thumb: string;
  kind: "image" | "pdf";
}

const SAMPLES: Sample[] = [
  {
    label: "fjord-export.png",
    file: "fjord-export.png",
    note: "12.1 MB · 3200 × 2133",
    thumb: "/samples/photo-1015.jpg",
    kind: "image",
  },
  {
    label: "ridge-camera.jpg",
    file: "ridge-camera.jpg",
    note: "5.2 MB · 4200 × 2800",
    thumb: "/samples/photo-1043.jpg",
    kind: "image",
  },
  {
    label: "scan-pack.pdf",
    file: "scan-pack.pdf",
    note: "1.2 MB · 9 pages",
    thumb: "/samples/scan-pack.png",
    kind: "pdf",
  },
];

const LIMITS = [
  { name: "ID scan", value: "JPEG · 500 KB", bytes: 500 * 1024 },
  { name: "Grant portal", value: "PDF · 2 MB · 300 DPI", bytes: 2 * 1024 * 1024 },
  { name: "Email", value: "any · 25 MB", bytes: 25 * 1024 * 1024 },
];

const VERDICTS = [
  { tone: "good" as const, label: "indistinguishable", bound: "38 dB and up" },
  { tone: "warn" as const, label: "softened", bound: "29 to 38 dB" },
  { tone: "bad" as const, label: "artifacted", bound: "under 29 dB" },
];

const KEYS = [
  { key: "space", what: "hold to see what changed" },
  { key: "L", what: "loupe" },
  { key: "enter", what: "save the file" },
  { key: "↑ ↓", what: "next file on the bench" },
];

interface Props {
  onOpen: () => void;
  onSample: (file: string) => void;
  onPickConstraint: (bytes: number) => void;
}

export function EmptyState({ onOpen, onSample, onPickConstraint }: Props) {
  return (
    <div className="flex min-h-0 flex-1">
      <div className="relative flex min-w-0 flex-1 flex-col px-14 xl:px-20">
        <div className="cropmarks pointer-events-none absolute inset-6">
          <span className="cm-b" />
        </div>

        <div className="flex flex-1 items-center justify-between gap-14">
          <div className="w-full max-w-[470px] shrink-0">
            <h1 className="text-[36px] font-medium leading-[1.1] tracking-[-0.025em] text-ink">
              Drop a file
            </h1>
            <p className="mt-3 max-w-[400px] text-[14px] leading-[1.55] text-ink-2">
              Images and PDFs, measured and re-encoded on this machine. Nothing is uploaded, and the
              original is never touched.
            </p>

            <div className="mt-7 flex items-center gap-3">
              <button
                onClick={onOpen}
                className="flex h-9 items-center gap-2 rounded-[6px] bg-ink px-4 text-[14px] font-medium text-paper transition-colors duration-150 hover:bg-white"
              >
                Choose a file
              </button>
              <span className="flex items-center gap-2 text-[12px] text-ink-3">
                or paste with
                <Keycap>
                  <Command size={12} strokeWidth={1.5} /> V
                </Keycap>
              </span>
            </div>

            <div className="mt-12">
              <p className="tag">samples</p>
              <div className="mt-2 border-t border-line">
                {SAMPLES.map((s) => (
                  <button
                    key={s.file}
                    onClick={() => onSample(s.file)}
                    className="group flex w-full items-center gap-3 border-b border-line py-3 text-left transition-colors duration-150 hover:bg-raise/60 cursor-pointer"
                  >
                    <span className="relative block h-8 w-12 shrink-0 overflow-hidden rounded-[4px] border border-line-strong bg-bench">
                      <img
                        src={s.thumb}
                        alt=""
                        loading="lazy"
                        className="h-full w-full object-cover opacity-90 transition-opacity duration-150 group-hover:opacity-100"
                      />
                    </span>
                    <span className="flex min-w-0 flex-1 items-center gap-2">
                      {s.kind === "pdf" ? (
                        <FileText size={15} strokeWidth={1.75} className="shrink-0 text-ink-2" />
                      ) : (
                        <ImageIcon size={15} strokeWidth={1.75} className="shrink-0 text-ink-2" />
                      )}
                      <span className="truncate text-[14px] font-medium text-ink">{s.label}</span>
                    </span>
                    <span className="num shrink-0 text-[12px] font-medium text-ink-2">{s.note}</span>
                    <ArrowRight
                      size={14}
                      strokeWidth={1.75}
                      className="shrink-0 text-ink-2 opacity-0 transition-opacity duration-150 group-hover:opacity-100"
                    />
                  </button>
                ))}
              </div>
            </div>
          </div>

          <SpecimenPreview onSample={onSample} />
        </div>
      </div>

      <aside className="flex w-[340px] shrink-0 flex-col border-l border-line bg-panel">
        <div className="px-6 pb-5 pt-6">
          <p className="tag">target limits</p>
          <p className="mt-2 text-[13px] leading-[1.5] text-ink-2">
            Preset size ceilings ready to test.
          </p>
          <div className="mt-4 border-t border-line">
            {LIMITS.map((c) => (
              <button
                key={c.name}
                onClick={() => onPickConstraint(c.bytes)}
                className="group flex w-full items-baseline justify-between gap-3 border-b border-line py-3 text-left transition-colors duration-150 hover:bg-raise/60 cursor-pointer"
              >
                <span className="text-[14px] font-medium text-ink-2 transition-colors duration-150 group-hover:text-ink">
                  {c.name}
                </span>
                <span className="num flex items-center gap-2 text-[12px] font-medium text-ink-2">
                  {c.value}
                  <ArrowRight
                    size={14}
                    strokeWidth={1.75}
                    className="opacity-0 transition-opacity duration-150 group-hover:opacity-100 text-ink"
                  />
                </span>
              </button>
            ))}
          </div>
        </div>

        <div className="border-t border-line px-6 pb-5 pt-5">
          <p className="tag">perceptual scale</p>
          <p className="mt-2 text-[13px] leading-[1.5] text-ink-2">
            Every export is compared against its native original.
          </p>
          <dl className="mt-3 space-y-2.5">
            {VERDICTS.map((v) => (
              <div key={v.label} className="flex items-center gap-2.5">
                <Dot tone={v.tone} />
                <dt className="truncate text-[13px] font-medium text-ink">{v.label}</dt>
                <dd className="num ml-auto shrink-0 whitespace-nowrap text-[12px] font-medium text-ink-2">
                  {v.bound}
                </dd>
              </div>
            ))}
          </dl>
        </div>

        <div className="mt-auto border-t border-line px-6 py-5">
          <p className="tag">shortcuts</p>
          <dl className="mt-2.5 space-y-2">
            {KEYS.map((k) => (
              <div key={k.key} className="flex items-center gap-3">
                <dt className="min-w-[56px]">
                  <Keycap>{k.key}</Keycap>
                </dt>
                <dd className="text-[12px] font-medium text-ink-2">{k.what}</dd>
              </div>
            ))}
          </dl>
        </div>
      </aside>
    </div>
  );
}

/* the bench with a specimen on it: one real file, framed, read, and held under a limit */
function SpecimenPreview({ onSample }: { onSample: (file: string) => void }) {
  const ticks = Array.from({ length: 21 });
  const ratio = 493 / 500;

  return (
    <button
      onClick={() => onSample("fjord-export.png")}
      className="group hidden w-[392px] shrink-0 self-center text-left lg:block"
      title="Open this sample"
    >
      <div className="relative h-[300px] overflow-hidden rounded-[6px] border border-line bg-bench">
        <img
          src="/samples/photo-1015.jpg"
          alt=""
          draggable={false}
          className="h-full w-full object-cover opacity-90 transition-opacity duration-150 group-hover:opacity-100"
        />
        <div className="cropmarks pointer-events-none absolute inset-3">
          <span className="cm-b" />
        </div>

        {/* loupe */}
        <div
          className="absolute size-[104px] overflow-hidden rounded-full border border-line-strong shadow-[0_14px_40px_rgba(0,0,0,0.55)]"
          style={{ left: "62%", top: "44%" }}
        >
          <div
            className="h-full w-full"
            style={{
              backgroundImage: "url(/samples/photo-1015.jpg)",
              backgroundSize: "460%",
              backgroundPosition: "62% 44%",
            }}
          />
          <span className="absolute left-1/2 top-0 h-2 w-px bg-white/60" />
          <span className="absolute bottom-0 left-1/2 h-2 w-px bg-white/60" />
          <span className="absolute left-0 top-1/2 h-px w-2 bg-white/60" />
          <span className="absolute right-0 top-1/2 h-px w-2 bg-white/60" />
        </div>

        <span className="num absolute left-3 top-3 rounded-[3px] bg-paper/80 px-1.5 py-0.5 text-[10px] text-ink-2">
          fjord-export.png
        </span>
      </div>

      {/* the readout */}
      <div className="mt-4 flex items-end gap-3">
        <span className="num text-[12px] leading-none text-ink-3">12.1 MB</span>
        <ArrowRight size={14} strokeWidth={1.5} className="mb-1 shrink-0 text-ink-3" />
        <span className="num text-[36px] leading-[0.85] tracking-[-0.03em] text-ink">493</span>
        <span className="num text-[12px] leading-none text-ink-3">KB</span>
        <span className="num mb-1 ml-auto text-[12px] leading-none text-good">-96%</span>
      </div>

      {/* the ruler, with the stop it settles against */}
      <div className="relative mt-3.5 h-[13px]">
        <div className="absolute inset-x-0 top-2 h-px bg-line-strong" />
        {ticks.map((_, i) => (
          <div
            key={i}
            className="absolute top-1 h-1 w-px"
            style={{
              left: `${(i / 20) * 100}%`,
              background: i % 5 === 0 ? "rgba(235,228,216,0.28)" : "rgba(235,228,216,0.13)",
            }}
          />
        ))}
        <div
          className="absolute inset-y-0 right-0 w-px border-l border-dashed"
          style={{ borderColor: "var(--color-accent)" }}
        />
        <div className="absolute inset-y-0 w-px bg-ink" style={{ left: `${ratio * 100}%` }}>
          <div className="absolute -left-[2px] -top-[1px] size-1 rounded-full bg-ink" />
        </div>
      </div>
      <div className="num mt-1 flex justify-between text-[11px] font-medium text-ink-3">
        <span>0</span>
        <span>500 KB</span>
      </div>
      <p className="mt-2 text-[12px] leading-[1.5] text-ink-2">
        One export, held under 500 KB. Still 26 dB, so it gets flagged.
      </p>
    </button>
  );
}
