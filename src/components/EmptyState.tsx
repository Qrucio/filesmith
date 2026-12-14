import { ArrowUpRight, Layers, Play, Plus, ShieldCheck, SquarePen } from "lucide-react";
import { haptic } from "../lib/haptics";

const samples = [
  { name: "fjord-export.png", preview: "fjord", details: "12.6 MB", type: "PNG" },
  { name: "ridge-clip.mp4", preview: "ridge", details: "2.69 MB", type: "MP4" },
  { name: "afterglow.flac", preview: "audio", details: "476 KB", type: "FLAC" },
  { name: "scan-pack.pdf", preview: "scan", details: "1.28 MB", type: "PDF" },
];

function Folder() {
  return (
    <div className="folder" aria-hidden>
      <svg className="folder-back" viewBox="0 0 180 134">
        <defs>
          <linearGradient id="back" x2="0" y2="1">
            <stop stopColor="#ffb86f" />
            <stop offset=".3" stopColor="#d96123" />
            <stop offset="1" stopColor="#a8350c" />
          </linearGradient>
        </defs>
        <path
          fill="url(#back)"
          stroke="#ffad65"
          d="M9 117 4 31Q3 22 13 22H59Q65 22 69 26L78 35Q81 38 88 38H166Q176 38 175 48L170 117Q169 128 159 128H20Q10 128 9 117Z"
        />
      </svg>
      <div className="paper">
        <span>PDF</span>
        <i />
        <i />
        <i />
        <i />
      </div>
      <img className="print" alt="" src="/samples/fjord.webp" draggable={false} />
      <svg className="folder-flap" viewBox="0 0 180 134">
        <defs>
          <linearGradient id="front" x2="0" y2="1">
            <stop stopColor="#ffbe77" />
            <stop offset=".48" stopColor="#ff9851" />
            <stop offset="1" stopColor="#f87b35" />
          </linearGradient>
          <filter id="grain">
            <feTurbulence baseFrequency=".82" numOctaves="3" stitchTiles="stitch" />
          </filter>
          <path id="flap" d="M2 65Q0 55 12 55H168Q180 55 178 65L170 118Q169 129 157 129H23Q11 129 10 118Z" />
          <clipPath id="paper-edge">
            <use href="#flap" />
          </clipPath>
        </defs>
        <use href="#flap" fill="url(#front)" stroke="#ffb36a" strokeWidth="1.2" />
        <g clipPath="url(#paper-edge)">
          <rect x="0" y="54" width="180" height="76" filter="url(#grain)" opacity=".16" />
          <path d="M5 61Q6 56 14 56H166Q174 56 175 61" fill="none" stroke="#ffdaa7" strokeWidth="1.6" />
          <path
            d="M12 121Q14 128 24 128H156Q166 128 168 121"
            fill="none"
            stroke="#c55720"
            strokeWidth="2"
            opacity=".4"
          />
          <g fill="none" strokeWidth="4" strokeLinecap="round" strokeLinejoin="round">
            <path d="M90 79V101M80 92 90 102 100 92" stroke="#ffc183" />
            <path d="M90 78V100M80 91 90 101 100 91" stroke="#b35320" />
          </g>
        </g>
      </svg>
    </div>
  );
}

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
          <i className="corner tl" />
          <i className="corner tr" />
          <i className="corner bl" />
          <i className="corner br" />
          <Folder />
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
            or paste files or text <kbd>{mod}</kbd> <kbd>V</kbd>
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
