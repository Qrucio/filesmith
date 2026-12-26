# FileSmith Agent Guide

## Verification & Testing

- **Always run locally after edits:** `npm run lint`, `npm run build`, and `npm test` (unit tests run in < 1s).
- **Scoped local E2E only:** Run only the spec file(s) covering your changes on Chromium with capped workers:
  `npx playwright test tests/<file>.spec.ts --project=chromium --workers=2`
- **Offload full cross-browser E2E to CI:** The full 3-browser suite (`chromium`, `firefox`, `webkit` across media/PDF/text pipelines) is CPU/RAM-intensive locally and runs automatically in `.github/workflows/ci.yml` on PRs and pushes to `main`. Only run the full `npm run test:e2e` suite locally if the user explicitly asks for it.
- **ffmpeg is required for media specs:** `tests/video-pipeline.spec.ts` generates fixtures with `ffmpeg`/`ffprobe` from `PATH`. CI installs the `ffmpeg` and `poppler-utils` apt packages before running Playwright; install them locally too if those specs fail with `spawnSync ffmpeg ENOENT` or `pdftoppm ENOENT`.
- **Avoid duplicate builds and port collisions:** After running `npm run build`, pass `SKIP_BUILD=1` to avoid rebuilding inside Playwright's `webServer`. Set `PLAYWRIGHT_PORT=<port>` when running E2E from a second worktree so tests do not collide on `4178`.
- **Compute & worktree hygiene:** Stop background Vite dev servers when you finish a task, and remove merged temporary worktrees so multiple Node/Chromium processes do not pile up in RAM.
