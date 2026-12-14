import { cpSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";

/** PDF.js requests these by name, on demand. Keep the original names and licenses. */
export function pdfAssets(): Plugin {
  const pkgPath = fileURLToPath(import.meta.resolve("pdfjs-dist/package.json"));
  const { version } = JSON.parse(readFileSync(pkgPath, "utf8")) as { version: string };
  const source = dirname(pkgPath);

  return {
    name: "pdfjs-assets",
    apply: "build",
    config() {
      return {
        define: {
          "import.meta.env.VITE_PDFJS_ASSET_DIR": JSON.stringify(`pdfjs/${version}/`),
        },
      };
    },
    writeBundle({ dir }) {
      if (!dir) return;
      const qpdf = dirname(fileURLToPath(import.meta.resolve("@lipoe/browser-qpdf")));
      for (const notice of ["LICENSE", "THIRD-PARTY-NOTICES"]) {
        cpSync(join(qpdf, "..", notice), join(dir, "pdfjs", "qpdf", notice));
      }
      for (const folder of ["cmaps", "standard_fonts", "wasm", "iccs"]) {
        cpSync(join(source, folder), join(dir, "pdfjs", version, folder), { recursive: true });
      }
    },
  };
}
