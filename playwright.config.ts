import { defineConfig } from "@playwright/test";

// The newer Playwright Firefox interceptor misses AVIF and WebP blob downloads.
process.env.PLAYWRIGHT_FIREFOX_LEGACY_DOWNLOADS ??= "1";

function launchEnv(extra: Record<string, string>) {
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (value !== undefined) env[key] = value;
  }
  return { ...env, ...extra };
}

const port = Number(process.env.PLAYWRIGHT_PORT || 4178);
const baseURL = `http://127.0.0.1:${port}`;
const skipBuild = Boolean(process.env.CI || process.env.SKIP_BUILD);

export default defineConfig({
  testDir: "./tests",
  testMatch: "*.spec.ts",
  // Cap parallel browser workers so media/PDF encoding tests do not saturate local CPU/RAM.
  workers: 2,
  use: {
    baseURL,
    reducedMotion: "reduce",
    screenshot: "only-on-failure",
  },
  projects: [
    {
      name: "chromium",
      use: {
        browserName: "chromium",
        channel: process.env.PLAYWRIGHT_CHANNEL,
        launchOptions: {
          args: ["--mute-audio"],
          env: launchEnv({ PULSE_SERVER: "/dev/null", PIPEWIRE_RUNTIME_DIR: "/nonexistent" }),
        },
      },
    },
    {
      name: "firefox",
      use: {
        browserName: "firefox",
        launchOptions: { firefoxUserPrefs: { "media.volume_scale": "0.0" } },
      },
    },
    {
      name: "webkit",
      use: {
        browserName: "webkit",
        launchOptions: {
          env: launchEnv(
            process.platform === "linux"
              ? { GST_PLUGIN_FEATURE_RANK: "fakeaudiosink:512,pulsesink:0,pipewiresink:0,alsasink:0,openalsink:0" }
              : {},
          ),
        },
      },
    },
  ],
  webServer: {
    command: skipBuild
      ? `npm run preview -- --host 127.0.0.1 --port ${port} --strictPort`
      : `npm run build && npm run preview -- --host 127.0.0.1 --port ${port} --strictPort`,
    url: baseURL,
    reuseExistingServer: !process.env.CI,
  },
  expect: { timeout: 15_000 },
  timeout: 45_000,
});
