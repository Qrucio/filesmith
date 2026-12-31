import { ArrowUpRight, Layers, Play, Plus, ShieldCheck, SquarePen } from "lucide-react";
import { haptic } from "../lib/haptics";

const samples = [
  { name: "fjord-export.png", preview: "fjord", details: "12.6 MB", type: "PNG" },
  { name: "ridge-clip.mp4", preview: "ridge", details: "2.69 MB", type: "MP4" },
  { name: "afterglow.flac", preview: "audio", details: "476 KB", type: "FLAC" },
  { name: "scan-pack.pdf", preview: "scan", details: "1.28 MB", type: "PDF" },
];

interface Props {
  onOpen: () => void;
  onWrite: () => void;
  onSample: (names: string[]) => void;
  loading: boolean;
  dragging: boolean;
  mod: string;
}

export function EmptyState({ onOpen, onWrite, onSample, loading, dragging, mod }: Props) {
  return (
    <main className="home">
      <div className="welcome">
        <section className={`dropzone ${dragging ? "dragging" : ""}`}>
          <h1>{dragging ? "Release to add files" : "Drop files here"}</h1>
          <p>Compress, convert and edit images, media and documents.</p>
          <div className="pick-row">
            <button
              type="button"
              className="primary choose"
              onClick={() => {
                haptic.tap();
                onOpen();
              }}
            >
              <Plus size={19} />
              Choose files
            </button>
            <button
              className="secondary choose"
              onClick={(event) => {
                event.stopPropagation();
                haptic.tap();
                onWrite();
              }}
            >
              <SquarePen size={18} />
              Text editor
            </button>
          </div>
          <div className="paste-hint">
            Paste files or text <kbd>{mod}</kbd> <kbd>V</kbd>
          </div>
          <div className="supported">
            JPEG <b /> PNG <b /> WebP <b /> AVIF <b /> PDF <b /> Audio <b /> Video <b /> Text
          </div>
        </section>
        <section className="samples">
          <div className="line">
            <h2>{loading ? "Opening sample…" : "Try a sample"}</h2>
            <button
              className="quiet"
              disabled={loading}
              onClick={() => {
                haptic.tap();
                onSample(samples.map((s) => s.name));
              }}
            >
              <Layers />
              Try a batch
            </button>
          </div>
          <div className="samples-grid">
            {samples.map((s) => (
              <button
                key={s.name}
                className="sample"
                disabled={loading}
                onClick={() => {
                  haptic.tap();
                  onSample([s.name]);
                }}
              >
                {s.preview === "audio" ? (
                  <span className="sample-wave" aria-hidden="true">
                    {[4, 8, 15, 24, 13, 8, 18, 29, 21, 10, 6, 13, 20, 11, 5].map((h, i) => (
                      <i key={i} style={{ height: h }} />
                    ))}
                  </span>
                ) : s.type === "MP4" ? (
                  <span className="sample-video" aria-hidden="true">
                    <img src={`/samples/${s.preview}.webp`} alt="" />
                    <Play size={14} fill="currentColor" />
                  </span>
                ) : (
                  <img src={`/samples/${s.preview}.webp`} alt="" />
                )}
                <span>
                  <strong>{s.name}</strong>
                  <small>
                    {s.type} <b /> {s.details}
                  </small>
                </span>
                <ArrowUpRight />
              </button>
            ))}
          </div>
        </section>
      </div>
      <footer>
        <ShieldCheck />
        Files stay on your device. Nothing is uploaded.
      </footer>
    </main>
  );
}
