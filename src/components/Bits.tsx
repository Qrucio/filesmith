import type { ButtonHTMLAttributes, ReactNode } from "react";
import { ChevronDown } from "lucide-react";

type Variant = "primary" | "ghost" | "quiet";

export function Button({
  variant = "ghost",
  className = "",
  children,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant }) {
  const base =
    "inline-flex items-center justify-center gap-2 h-9 px-4 rounded-[6px] text-[14px] font-medium transition-colors duration-150 disabled:opacity-40 disabled:cursor-not-allowed whitespace-nowrap";
  const styles: Record<Variant, string> = {
    primary: "bg-ink text-paper hover:bg-white",
    ghost: "border border-line text-ink hover:border-line-strong hover:bg-raise",
    quiet: "text-ink-2 hover:text-ink hover:bg-raise",
  };
  return (
    <button className={`${base} ${styles[variant]} ${className}`} {...rest}>
      {children}
    </button>
  );
}

export function Rule({ className = "" }: { className?: string }) {
  return <div className={`h-px bg-line ${className}`} />;
}

export function Dot({ tone, pulse = false }: { tone: "good" | "warn" | "bad" | "idle"; pulse?: boolean }) {
  const color =
    tone === "good" ? "var(--color-good)" : tone === "warn" ? "var(--color-warn)" : tone === "bad" ? "var(--color-bad)" : "var(--color-ink-3)";
  return (
    <span
      className={`inline-block size-[6px] rounded-full shrink-0 ${pulse ? "pulse" : ""}`}
      style={{ background: color }}
    />
  );
}

export function Keycap({ children }: { children: ReactNode }) {
  return (
    <kbd className="num inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[4px] border border-line bg-raise px-1 text-[10px] text-ink-2">
      {children}
    </kbd>
  );
}

export function Chip({
  label,
  value,
  active,
  hasMenu = true,
  onClick,
}: {
  label: string;
  value: string;
  active?: boolean;
  pinned?: boolean;
  hasMenu?: boolean;
  onClick?: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={`group relative flex h-13 min-w-0 flex-1 flex-col items-start justify-center rounded-[7px] border px-3 text-left transition-all duration-150 cursor-pointer ${
        active
          ? "border-accent bg-raise shadow-[0_2px_8px_rgba(0,0,0,0.4)] ring-1 ring-accent/30"
          : "border-line-strong bg-raise/50 hover:border-ink-2/60 hover:bg-raise active:scale-[0.99]"
      }`}
    >
      <div className="flex w-full items-center justify-between gap-1">
        <span className={`tag leading-none transition-colors duration-150 ${active ? "text-accent" : "text-ink-2 group-hover:text-ink"}`}>
          {label}
        </span>
        {hasMenu ? (
          <ChevronDown
            size={13}
            strokeWidth={1.75}
            className={`shrink-0 transition-transform duration-150 ${
              active ? "rotate-180 text-accent" : "text-ink-3 group-hover:text-ink-2"
            }`}
          />
        ) : (
          <span className="size-1.5 rounded-full bg-line-strong group-hover:bg-ink-2 transition-colors duration-150" />
        )}
      </div>
      <span className="num mt-1.5 truncate text-[13px] font-medium leading-none text-ink">
        {value}
      </span>
    </button>
  );
}
