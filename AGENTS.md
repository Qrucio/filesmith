# FileSmith Agent Guide

## Verification & Testing

- **Always run locally after edits:** `npm run lint`, `npm run build`, and `npm test` (unit tests run in < 1s).
- **Scoped local E2E only:** Run only the spec file(s) covering your changes on Chromium with capped workers:
  `npx playwright test tests/<file>.spec.ts --project=chromium --workers=2`
- **Offload full cross-browser E2E to CI:** The full 3-browser suite (`chromium`, `firefox`, `webkit` across media/PDF/text pipelines) is CPU/RAM-intensive locally and runs automatically in `.github/workflows/ci.yml` on PRs and pushes to `main`. Only run the full `npm run test:e2e` suite locally if the user explicitly asks for it.
- **ffmpeg is required for media specs:** `tests/video-pipeline.spec.ts` and `tests/audio-pipeline.spec.ts` generate fixtures with `ffmpeg`/`ffprobe` from `PATH`. CI installs the `ffmpeg` apt package before running Playwright; install it locally too if those specs fail with `spawnSync ffmpeg ENOENT`.
