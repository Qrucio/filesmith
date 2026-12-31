# FileSmith Agent Guide

## Verification & Testing

- **Always run locally after edits:** `npm run lint`, `npm run build`, and `npm test` (unit tests run in < 1s).
- **Scoped local E2E only:** Run only the spec file(s) covering your changes on Chromium with capped workers:
  `npx playwright test tests/<file>.spec.ts --project=chromium --workers=2`
- **Offload full cross-browser E2E to CI:** The full 3-browser suite (`chromium`, `firefox`, `webkit` across media/PDF/text pipelines) is CPU/RAM-intensive locally and runs automatically in `.github/workflows/ci.yml` on PRs and pushes to `main`. Only run the full `npm run test:e2e` suite locally if the user explicitly asks for it.
- **ffmpeg is required for media specs:** `tests/video-pipeline.spec.ts` generates fixtures with `ffmpeg`/`ffprobe` from `PATH`. CI installs the `ffmpeg` and `poppler-utils` apt packages before running Playwright; install them locally too if those specs fail with `spawnSync ffmpeg ENOENT` or `pdftoppm ENOENT`.
- **Avoid duplicate builds and port collisions:** After running `npm run build`, pass `SKIP_BUILD=1` to avoid rebuilding inside Playwright's `webServer`. Set `PLAYWRIGHT_PORT=<port>` when running E2E from a second worktree so tests do not collide on `4178`.
- **Compute & worktree hygiene:** Stop background Vite dev servers when you finish a task, and remove merged temporary worktrees so multiple Node/Chromium processes do not pile up in RAM.

## Desktop Releases & OTA Updates

- **Rust toolchain PATH:** Prepend `$HOME/.cargo/bin` to `PATH` before running `cargo` (`export PATH="$HOME/.cargo/bin:$PATH"`). The distro `/usr/bin/cargo` (1.93) is too old for the pinned `rune` crate; rustup's toolchain (1.99+) is in `$HOME/.cargo/bin`.
- **How OTA works:** `desktop/src/updater.rs` polls `https://github.com/Qrucio/filesmith/releases/latest/download/latest.json` (max once every 6h; manual via the home screen version label or tab-strip Open menu **Check for updates…**). It validates HTTPS + GitHub host allowlist, SHA-256, byte size, zip entry name, and executable magic, atomically swaps the binary in place, and relaunches via `Tx::request_relaunch_with_reason(QuitReason::Update)`. Opt out with `FILESMITH_NO_UPDATE_CHECK=1`.
- **One-command release:** From a clean tree on the target branch, run:
  ```sh
  scripts/release-desktop.sh patch   # or minor | major | X.Y.Z
  ```
  It bumps `desktop/Cargo.toml` and `desktop/Info.plist`, syncs `desktop/Cargo.lock`, commits, creates tag `vX.Y.Z`, and pushes both. Pushing `v*` triggers `.github/workflows/desktop-release.yml` to run `cargo test --locked`, build `linux-x86_64`, package `filesmith-vX.Y.Z-linux-x86_64.zip` + `latest.json` + `SHA256SUMS.txt`, and publish a GitHub Release.
- **If the `gh` OAuth token lacks `workflow` scope:** GitHub rejects pushing `.github/workflows/*.yml` changes unless the token has `workflow` scope. Workaround: package locally on Linux (using `desktop/target/release/filesmith`, `desktop/install-linux.sh`, `public/samples/*`, `desktop/art/app-icon.{svg,png}`, `desktop/fonts/OFL.txt`, `desktop/MEDIA-LICENSES.txt`), generate `latest.json` + `SHA256SUMS.txt`, and upload via `gh release create vX.Y.Z ... --latest`. Never check in secrets.
- **Local tests note:** In sandboxes without `libmpv.so.2`/`pdftoppm`/`libpoppler-glib.so.8`, the 5 `mpv::tests::*` and 3 `pdf`/`pdf_raster` tests fail for missing system libs; run `cargo test --locked --manifest-path desktop/Cargo.toml updater::tests` and CI installs `libmpv-dev libpoppler-glib-dev poppler-utils ffmpeg` to run the full desktop suite.
- **Installing locally from a release:** Download `https://github.com/Qrucio/filesmith/releases/latest/download/filesmith-vX.Y.Z-linux-x86_64.zip` (or extract the built bundle), run `sh install-linux.sh` to install to `${XDG_DATA_HOME:-$HOME/.local/share}/filesmith/filesmith`, and verify with `"${XDG_DATA_HOME:-$HOME/.local/share}/filesmith/filesmith" --version`.
- **Links to give the user:**
  - Always-latest page: `https://github.com/Qrucio/filesmith/releases/latest`
  - Direct zip URL: `https://github.com/Qrucio/filesmith/releases/download/vX.Y.Z/filesmith-vX.Y.Z-linux-x86_64.zip`
- **Cross-platform caveat:** Currently only `linux-x86_64` is packaged because Linux lazily loads `libmpv.so.2`/`libpoppler-glib.so.8`, while `desktop/src/mpv.rs` uses `#[link(name = "mpv")]` on macOS/Windows. Add those targets to `desktop-release.yml` and `latest.json` (`macos-aarch64`, `macos-x86_64`, `windows-x86_64`) once mpv linkage/bundling is wired up.
