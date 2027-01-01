import { ArrowLeftRight } from "lucide-react";
import { haptic } from "../lib/haptics";

interface Props {
  split: number;
  setSplit: (value: number) => void;
  width: number;
  captureTouch: boolean;
}

export function CompareSlider({ split, setSplit, width, captureTouch }: Props) {
  return (
    <>
      <span style={{ opacity: (split - 22) / 4 }} className="badge left" aria-hidden="true">
        Original
      </span>
      <span style={{ opacity: (78 - split) / 4 }} className="badge right" aria-hidden="true">
        Output
      </span>
      <div
        className="split"
        style={{ transform: `translateX(${(split / 100) * width}px)` }}
      >
        <ArrowLeftRight />
      </div>
      <input
        type="range"
        min="0"
        max="100"
        step="0.1"
        value={split}
        style={{ touchAction: captureTouch ? "none" : undefined }}
        aria-label="Compare original with output"
        onDoubleClick={() => {
          haptic.snap();
          setSplit(50);
        }}
        onChange={(e) => {
          const next = e.currentTarget.valueAsNumber;
          const nearCenter = Math.abs(split - 50) <= 1.5;
          const crosses = (split - 50) * (next - 50) <= 0;
          if (next === 0 || next === 100 || (!nearCenter && (crosses || Math.abs(next - 50) <= 1.5))) {
            haptic.snap();
          }
          setSplit(next);
        }}
      />
    </>
  );
}
