import { defineConfig } from "@playwright/test";

// The newer Playwright Firefox interceptor misses AVIF and WebP blob downloads.
process.env.PLAYWRIGHT_FIREFOX_LEGACY_DOWNLOADS ??= "1";

export default defineConfig({
  testDir: "./tests",
  testMatch: "*.spec.ts",
  use: {
    baseURL: "http://127.0.0.1:4178",
    reducedMotion: "reduce",
    screenshot: "only-on-failure",
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium", channel: process.env.PLAYWRIGHT_CHANNEL } },
    { name: "firefox", use: { browserName: "firefox" } },
    { name: "webkit", use: { browserName: "webkit" } },
  ],
  webServer: {
    command: "npm run build && npm run preview -- --host 127.0.0.1 --port 4178 --strictPort",
    url: "http://127.0.0.1:4178",
  },
  expect: { timeout: 15_000 },
  timeout: 45_000,
});
