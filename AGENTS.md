# FileSmith Agent Guide

## Verification & Testing

- **Always run locally after edits:** `npm run lint`, `npm run build`, and `npm test` (unit tests run in < 1s).
- **Scoped local E2E only:** Run only the spec file(s) covering your changes on Chromium with capped workers:
  `npx playwright test tests/<file>.spec.ts --project=chromium --workers=2`
- **Offload full cross-browser E2E to CI:** The full 3-browser suite (`chromium`, `firefox`, `webkit` across media/PDF/text pipelines) is CPU/RAM-intensive locally and runs automatically in `.github/workflows/ci.yml` on PRs and pushes to `main`. Only run the full `npm run test:e2e` suite locally if the user explicitly asks for it.
- **ffmpeg is required for media specs:** `tests/video-pipeline.spec.ts` generates fixtures with `ffmpeg`/`ffprobe` from `PATH`. CI installs the `ffmpeg` and `poppler-utils` apt packages before running Playwright; install them locally too if those specs fail with `spawnSync ffmpeg ENOENT` or `pdftoppm ENOENT`.
- **Avoid duplicate builds and port collisions:** After running `npm run build`, pass `SKIP_BUILD=1` to avoid rebuilding inside Playwright's `webServer`. Set `PLAYWRIGHT_PORT=<port>` when running E2E from a second worktree so tests do not collide on `4178`.
- **Compute & worktree hygiene:** Stop background Vite dev servers when you finish a task, and remove merged temporary worktrees so multiple Node/Chromium processes do not pile up in RAM.

## FileSmith Dev on Fedora

- For a requested Dev update, run `scripts/deploy-dev` from t3os. It builds locally, runs the scroll regression, signs the build and waits for the paired Fedora receiver to confirm the installed SHA-256. Leave running windows and the stable installation alone. Routine updates require no remote agent.
- For PDF rendering changes, also run `python3 desktop/tests/pdf-window-scroll.py /path/to/filesmith` on the release binary before delivery. The test uses Xvfb, xauth, xdotool and Pillow to sample a private window while scrolling annotated and plain PDFs. The complementary `pdf_scroll` Cargo test exercises Rune's transition to idle on every run.

## Desktop Releases & OTA Updates

- **Rust toolchain PATH:** Prepend `$HOME/.cargo/bin` to `PATH` before running `cargo` (`export PATH="$HOME/.cargo/bin:$PATH"`). The distro `/usr/bin/cargo` (1.93) is too old for the pinned `rune` crate; rustup's toolchain (1.99+) is in `$HOME/.cargo/bin`.
- **Release from Linux x86_64** on a clean branch containing the desktop updater and these scripts. Use the rustup PATH above. Use an Ubuntu builder with the Ubuntu archive keyring. Install zip, unzip, Python 3, Node, gh, curl, patchelf, bubblewrap, libmpv2, libpoppler-glib8, poppler-utils and ffmpeg. On t3os, set `TMPDIR=/data/tmp` and reuse a compatible Cargo target with `CARGO_TARGET_DIR` if disk space is low.
  ```sh
  scripts/release-desktop.sh patch   # or minor | major | X.Y.Z
  ```
  This bumps the package, lockfile and plist. By default it tests, builds, checks the installer, pushes the branch and tag atomically and publishes the ZIP, checksums and manifest through gh. No workflow token is needed. For a local rehearsal, `--no-push --build-local` still creates a local commit and tag. To resume after a failed upload, check out the exact tag, confirm no release exists and run `scripts/package-desktop.sh && scripts/publish-desktop.sh vX.Y.Z`. Never overwrite published assets.
- **Linux runtime**. Release only the packaged executable. The v0.1.1 updater extracts just `filesmith`, so the embedded runtime must survive a binary-only update. Packaging resolves Ubuntu packages in a private apt directory and tests the executable in an offline bubblewrap environment without system media or PDF packages. Preserve the 200 MiB ZIP and 250 MiB executable limits. Run `filesmith --check-runtime` to test the bundled video, audio and PDF samples without a GUI.
- **Optional GitHub Actions**. With workflow permission, move `scripts/desktop-release.yml` to `.github/workflows/desktop-release.yml` and commit before cutting the next tag. The release command then delegates packaging and publishing to Actions. Keep the same scripts for local releases and CI.
- **After every stable release**, run the live updater test from the released commit. It fetches the public manifest and ZIP, validates the size and SHA-256, replaces a temporary executable and checks its version.
  ```sh
  cargo test --release --locked --manifest-path desktop/Cargo.toml updater::tests::public_release_round_trip -- --ignored
  ```
- **Updater behavior**. FileSmith checks on startup and every six hours while open, respecting the previous check time. Automatic updates download, verify and replace the executable in the background. Manual checks use the home version label or main menu and can reveal progress or restore a dismissed restart prompt. Only **Restart to update** requests a relaunch, using the unsaved-document guard and the saved install path on Linux. Set `FILESMITH_NO_UPDATE_CHECK=1` to disable automatic checks.
- **Linux update cleanup**. Keep the runtime inventory embedded and ensure the managed cache remains locked for the app lifetime. The first GUI launch after replacement prunes obsolete unlocked caches and abandoned FileSmith staging files. The v0.1.3 inventory comes from that published binary's appended ZIP. Never glob-delete generic temporary files or user downloads. Verify a real upgrade with a separate cache and state directory.
- **Installing locally from a release:** Download `https://github.com/Qrucio/filesmith/releases/latest/download/filesmith-vX.Y.Z-linux-x86_64.zip` (or extract the built bundle), run `sh install-linux.sh` to install to `${XDG_DATA_HOME:-$HOME/.local/share}/filesmith/filesmith`, and verify with `"${XDG_DATA_HOME:-$HOME/.local/share}/filesmith/filesmith" --version`.
- **Links to give the user:**
  - Always-latest page: `https://github.com/Qrucio/filesmith/releases/latest`
  - Direct zip URL: `https://github.com/Qrucio/filesmith/releases/download/vX.Y.Z/filesmith-vX.Y.Z-linux-x86_64.zip`
- **Cross-platform caveat:** Currently only `linux-x86_64` is packaged because Linux lazily loads `libmpv.so.2`/`libpoppler-glib.so.8`, while `desktop/src/mpv.rs` uses `#[link(name = "mpv")]` on macOS/Windows. Add those targets to the release scripts and `latest.json` (`macos-aarch64`, `macos-x86_64`, `windows-x86_64`) once mpv linkage/bundling is wired up.
