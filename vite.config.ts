import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { pdfAssets } from "./pdfAssets.ts";

export default defineConfig({
  plugins: [react(), pdfAssets()],
  // Keep the lazily loaded PDF engine cacheable across edits to the workbench.
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [{ name: "pdfjs", test: /node_modules\/pdfjs-dist\/legacy\/build\/pdf\.mjs/ }],
        },
      },
    },
  },
  worker: { format: "es" },
  optimizeDeps: {
    include: [
      "docx",
      "pdfmake/build/pdfmake",
      "pdfmake/build/vfs_fonts",
      "mammoth",
      "pdf-lib",
      "mediabunny",
      "@mediabunny/mp3-encoder",
      "@mediabunny/aac-encoder",
      "@mediabunny/flac-encoder",
    ],
    exclude: ["@lipoe/browser-qpdf", "@jsquash/jpeg", "@jsquash/avif", "@jsquash/webp", "@jsquash/oxipng"],
  },
});
