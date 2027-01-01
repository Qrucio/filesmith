import { cpSync, rmSync, writeFileSync } from "node:fs";
import sharp from "sharp";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { pdfAssets } from "../pdfAssets.ts";

const icons = Object.fromEntries([16, 32, 48, 128].map((size) => [size, "icon-" + size + ".png"]));
const shared = {
  icons,
  manifest_version: 3,
  name: "FileSmith PDF Viewer",
  version: "1.1.1",
  description: "Read and annotate PDFs locally with FileSmith’s shape-snapping ink, highlights, search, rotate, grid view, and print controls.",
  action: { default_icon: icons, default_title: "Open a PDF in FileSmith" },
  content_security_policy: { extension_pages: "script-src 'self' 'wasm-unsafe-eval'; object-src 'none'" },
};
const manifests = {
  chrome: {
    minimum_chrome_version: "151",
    mime_types_handler: { "application/pdf": { handler_url: "viewer.html", can_embed: true } },
    background: { service_worker: "action.js" },
  },
  firefox: {
    browser_specific_settings: { gecko: {
      id: "pdf-viewer@filesmith.dev", strict_min_version: "140.0",
      data_collection_permissions: { required: ["none"] },
    } },
    permissions: ["storage", "webRequest", "webRequestBlocking"],
    host_permissions: ["http://*/*", "https://*/*"],
    background: { scripts: ["action.js", "firefox.js"] },
    web_accessible_resources: [{ resources: ["viewer.html"], matches: ["<all_urls>"] }],
  },
};

export default defineConfig({
  build: { copyPublicDir: false, outDir: "dist-extension/chrome", rolldownOptions: { input: "viewer.html" } },
  plugins: [react(), pdfAssets(), {
    name: "package-viewers",
    async closeBundle() {
      const base = "dist-extension/chrome";
      for (const [size, name] of Object.entries(icons)) {
        await sharp("public/favicon.svg").resize(Number(size)).png().toFile(base + "/" + name);
      }
      cpSync("public/favicon.svg", base + "/favicon.svg");
      cpSync("public/fonts", base + "/fonts", { recursive: true });
      cpSync("extension/action.js", base + "/action.js");
      cpSync("node_modules/pdfjs-dist/LICENSE", base + "/pdfjs/LICENSE");
      rmSync("dist-extension/firefox", { recursive: true, force: true });
      cpSync(base, "dist-extension/firefox", { recursive: true });
      cpSync("extension/firefox.js", "dist-extension/firefox/firefox.js");
      for (const [name, manifest] of Object.entries(manifests)) {
        writeFileSync("dist-extension/" + name + "/manifest.json", JSON.stringify({ ...shared, ...manifest }, null, 2));
      }
    },
  }],
});
