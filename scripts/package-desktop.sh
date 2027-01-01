#!/usr/bin/env bash
# Build and stage the Linux release locally or on a GitHub runner.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
[[ $(uname -sm) == "Linux x86_64" ]]
version=$(awk -F'"' '/^version = /{print $2; exit}' desktop/Cargo.toml)
tag="v$version"
asset="filesmith-$tag-linux-x86_64.zip"
repo="https://github.com/Qrucio/filesmith"
out="$PWD/dist-release/$tag"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out" "$stage/bundle/art" "$stage/bundle/samples"

cargo test --release --locked --manifest-path desktop/Cargo.toml
# Build against Noble's libm and static OpenSSL archives. Startup requires
# only glibc and libgcc, even before the runtime has been unpacked.
scripts/linux-runtime.sh "$stage"
python3 scripts/linux-runtime.py "$stage"
runtime_sha=$(sha256sum "$stage/runtime.zip" | cut -d' ' -f1)
FILESMITH_RUNTIME_SHA256="$runtime_sha" FILESMITH_RUNTIME_INDEX="$(cat "$stage/runtime-index.json")" \
  cargo rustc --release --locked \
  --manifest-path desktop/Cargo.toml --bin filesmith -- -L "native=$stage/link"
install -s -m 755 "${CARGO_TARGET_DIR:-desktop/target}/release/filesmith" "$stage/bundle/filesmith"
cat "$stage/runtime.zip" >> "$stage/bundle/filesmith"
# The first OTA client only accepts an executable up to 250 MiB.
test "$(stat -c %s "$stage/bundle/filesmith")" -le $((250*1024*1024))
test "$("$stage/bundle/filesmith" --version)" = "filesmith $version"
glibc=$(readelf -V "$stage/bundle/filesmith" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
echo "Highest glibc symbol version: $glibc"
if [[ $(printf '%s\n' "$glibc" GLIBC_2.39 | sort -V | tail -1) != GLIBC_2.39 ]]; then
  echo "Rebuild with Ubuntu 24.04 compatible libraries." >&2
  exit 1
fi

install -m 755 desktop/install-linux.sh "$stage/bundle/"
cp public/samples/* "$stage/bundle/samples/"
cp desktop/art/app-icon.{svg,png} "$stage/bundle/art/"
cp "$stage/runtime/THIRD-PARTY.txt" "$stage/bundle/"
cp desktop/fonts/OFL.txt desktop/MEDIA-LICENSES.txt "$stage/bundle/"
cat > "$stage/bundle/README.txt" <<EOF
FileSmith $tag for Linux x86_64 (glibc 2.39+)

Extract the ZIP and run sh install-linux.sh in the extracted folder.
Open FileSmith from the applications menu. You can also run ./filesmith directly.

FileSmith checks for updates every six hours while open and installs them in
the background when the application folder is writable. Choose Restart to update
or dismiss the notification to use the update on your next launch.
Use Check for updates in the upper-left menu to check manually.
Set FILESMITH_NO_UPDATE_CHECK=1 to disable automatic checks and downloads.

The executable includes the audio, video and PDF runtimes. Installation or
first launch unpacks about 260 MiB into your user cache. No additional packages needed.
See THIRD-PARTY.txt for runtime notices and corresponding source links.
EOF
(cd "$stage/bundle" && zip -qr "$stage/$asset" .)
test "$(stat -c %s "$stage/$asset")" -le $((200*1024*1024))
mv "$stage/$asset" "$out/"
(
  cd "$out"
  sha256sum "$asset" > SHA256SUMS.txt
  python3 - "$version" "$repo" "$asset" <<'PY'
import json
import sys
from pathlib import Path

version, repo, asset = sys.argv[1:]
manifest = {
    "version": version,
    "notes_url": f"{repo}/releases/tag/v{version}",
    "platforms": {
        "linux-x86_64": {
            "url": f"{repo}/releases/download/v{version}/{asset}",
            "sha256": Path("SHA256SUMS.txt").read_text().split()[0],
            "size": Path(asset).stat().st_size,
            "entry": "filesmith",
        }
    },
}
Path("latest.json").write_text(json.dumps(manifest, indent=2) + "\n")
PY
  unzip -q "$asset" -d "$stage/check"
  XDG_CACHE_HOME="$stage/cache" XDG_DATA_HOME="$stage/data" sh "$stage/check/install-linux.sh"
  test "$("$stage/data/filesmith/filesmith" --version)" = "filesmith $version"
)
scripts/check-linux-runtime.sh "$stage/data/filesmith/filesmith" "$stage/root"
echo "Release files ready in $out"
