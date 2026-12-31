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

if [ "$PUSH" = 1 ]; then
  BRANCH=$(git symbolic-ref --short HEAD)
  if [ ! -f .github/workflows/desktop-release.yml ]; then
    gh auth status --hostname github.com >/dev/null
    BUILD_LOCAL=1
  fi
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

  cargo metadata --format-version 1 --manifest-path desktop/Cargo.toml --filter-platform x86_64-unknown-linux-gnu > /dev/null
fi

if [ "$BUILD_LOCAL" = 1 ]; then
  scripts/package-desktop.sh
fi

if [ "$NEXT" != "$CUR" ]; then
  git add desktop/Cargo.toml desktop/Cargo.lock desktop/Info.plist
  git commit -m "chore(desktop): release ${TAG}"
fi
git tag -a "$TAG" -m "FileSmith ${TAG}"

if [ "$PUSH" = 1 ]; then
  git push --atomic origin "$BRANCH" "$TAG"
  if [ -f .github/workflows/desktop-release.yml ]; then
    echo "Release workflow: https://github.com/Qrucio/filesmith/actions/workflows/desktop-release.yml"
  else
    scripts/publish-desktop.sh "$TAG"
  fi
fi
