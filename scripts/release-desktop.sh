#!/usr/bin/env bash
# Cut and publish a FileSmith desktop release (Linux x86_64 + latest.json manifest).
# Usage:
#   scripts/release-desktop.sh patch|minor|major|X.Y.Z [--no-push] [--build-local]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Ensure rustup toolchain takes precedence over older distro /usr/bin/cargo.
if [ -d "$HOME/.cargo/bin" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi

ARG="${1:-}"
shift || true
PUSH=1
BUILD_LOCAL=0
for opt in "$@"; do
  case "$opt" in
    --no-push) PUSH=0 ;;
    --build-local) BUILD_LOCAL=1 ;;
    *) echo "Unknown option: $opt" >&2; exit 2 ;;
  esac
done

if [ -z "$ARG" ]; then
  echo "Usage: $0 patch|minor|major|X.Y.Z [--no-push] [--build-local]" >&2
  exit 2
fi

if [ -n "$(git status --porcelain)" ]; then
  echo "Working tree is dirty. Commit or stash changes first." >&2
  exit 1
fi

CUR="$(awk -F'"' '/^version = /{print $2; exit}' desktop/Cargo.toml)"
NEXT="$(node -e '
  const [cur, arg] = process.argv.slice(1);
  if (/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(arg)) {
    console.log(arg);
    process.exit(0);
  }
  const m = cur.match(/^(\d+)\.(\d+)\.(\d+)/);
  if (!m) throw new Error("Cannot parse current version: " + cur);
  let [maj, min, pat] = m.slice(1).map(Number);
  if (arg === "patch") pat++;
  else if (arg === "minor") { min++; pat = 0; }
  else if (arg === "major") { maj++; min = 0; pat = 0; }
  else throw new Error("Invalid bump or version: " + arg);
  console.log(`${maj}.${min}.${pat}`);
' "$CUR" "$ARG")"

TAG="v${NEXT}"
if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "Tag $TAG already exists." >&2
  exit 1
fi

echo "Releasing FileSmith Desktop: $CUR -> $NEXT ($TAG)"

if [ "$NEXT" != "$CUR" ]; then
  node -e '
    const fs = require("fs");
    const next = process.argv[1];
    let cargo = fs.readFileSync("desktop/Cargo.toml", "utf8");
    const nextCargo = cargo.replace(/^version = "[^"]+"/m, `version = "${next}"`);
    if (nextCargo === cargo) throw new Error("Failed to update desktop/Cargo.toml");
    fs.writeFileSync("desktop/Cargo.toml", nextCargo);

    let plist = fs.readFileSync("desktop/Info.plist", "utf8");
    const nextPlist = plist.replace(
      /(<key>CFBundleShortVersionString<\/key>\s*<string>)[^<]+(<\/string>)/,
      `$1${next}$2`
    );
    if (nextPlist === plist) throw new Error("Failed to update desktop/Info.plist");
    fs.writeFileSync("desktop/Info.plist", nextPlist);
  ' "$NEXT"

  cargo check --manifest-path desktop/Cargo.toml
  git add desktop/Cargo.toml desktop/Cargo.lock desktop/Info.plist
  git commit -m "chore(desktop): release ${TAG}"
fi

git tag -a "$TAG" -m "FileSmith ${TAG}"

if [ "$PUSH" = "1" ]; then
  BRANCH="$(git rev-parse --abbrev-ref HEAD)"
  git push origin "$BRANCH" "$TAG"
  echo ""
  echo "Pushed $BRANCH and $TAG."
  echo "Release workflow: https://github.com/Qrucio/filesmith/actions/workflows/desktop-release.yml"
  echo "Latest release:   https://github.com/Qrucio/filesmith/releases/latest"
  echo "Direct zip link:  https://github.com/Qrucio/filesmith/releases/download/${TAG}/filesmith-${TAG}-linux-x86_64.zip"
fi

if [ "$BUILD_LOCAL" = "1" ]; then
  cargo build --locked --release --manifest-path desktop/Cargo.toml
  ASSET="filesmith-${TAG}-linux-x86_64.zip"
  STAGE="$(mktemp -d)"
  trap 'rm -rf "$STAGE"' EXIT
  OUT="$ROOT/dist-release"
  mkdir -p "$STAGE/filesmith/samples" "$STAGE/filesmith/art" "$OUT"
  cp desktop/target/release/filesmith "$STAGE/filesmith/filesmith"
  strip "$STAGE/filesmith/filesmith" || true
  chmod 755 "$STAGE/filesmith/filesmith"
  cp desktop/install-linux.sh "$STAGE/filesmith/install-linux.sh"
  chmod 755 "$STAGE/filesmith/install-linux.sh"
  cp public/samples/* "$STAGE/filesmith/samples/"
  cp desktop/art/app-icon.svg desktop/art/app-icon.png "$STAGE/filesmith/art/"
  cp desktop/fonts/OFL.txt desktop/MEDIA-LICENSES.txt "$STAGE/filesmith/"
  python3 - "$STAGE/filesmith" "$OUT/${ASSET}" <<'PY'
import os, sys, zipfile
src, dst = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(dst, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for root, _, files in os.walk(src):
        for name in sorted(files):
            full = os.path.join(root, name)
            rel = os.path.relpath(full, src)
            st = os.stat(full)
            info = zipfile.ZipInfo(rel)
            info.external_attr = (st.st_mode & 0xFFFF) << 16
            with open(full, "rb") as f:
                zf.writestr(info, f.read(), compress_type=zipfile.ZIP_DEFLATED)
PY
  echo "Local bundle: $OUT/${ASSET}"
fi
