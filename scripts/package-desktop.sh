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
# Ubuntu 26.04's new libm symbols would prevent launch on Ubuntu 24.04.
# Link against Noble's signed archive package without installing it on the host.
link=()
if [[ -f /usr/share/keyrings/ubuntu-archive-keyring.gpg ]] &&
   dpkg --compare-versions "$(getconf GNU_LIBC_VERSION | cut -d' ' -f2)" ge 2.43; then
  (
    cd "$stage"
    mkdir -p lists/partial link
    echo 'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://archive.ubuntu.com/ubuntu noble main' > noble.list
    opts=(-o Dir::Etc::sourcelist="$PWD/noble.list" -o Dir::Etc::sourceparts=-
          -o Dir::State::lists="$PWD/lists" -o Acquire::Languages=none
          -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache=)
    apt-get "${opts[@]}" update
    apt-get "${opts[@]}" download libc6/noble
    dpkg-deb --extract libc6*.deb libc
    ln -s "$PWD/libc/usr/lib/x86_64-linux-gnu/libm.so.6" link/libm.so
  )
  link=(-L "native=$stage/link")
fi
cargo rustc --release --locked --manifest-path desktop/Cargo.toml --bin filesmith -- "${link[@]}"
install -s -m 755 "${CARGO_TARGET_DIR:-desktop/target}/release/filesmith" "$stage/bundle/filesmith"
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
cp desktop/fonts/OFL.txt desktop/MEDIA-LICENSES.txt "$stage/bundle/"
cat > "$stage/bundle/README.txt" <<EOF
FileSmith $tag for Linux x86_64 (glibc 2.39+, OpenSSL 3)

Extract the ZIP and run sh install-linux.sh in the extracted folder.
Open FileSmith from the applications menu. You can also run ./filesmith directly.

FileSmith checks for updates on startup at most once every six hours.
Choose Update and then Restart when a new version is available.
Use Check for updates in the Open menu to check manually.

Media playback uses libmpv.so.2. PDF features use Poppler GLib and
poppler-utils. Install ffmpeg for audio waveforms and fallback decoding.
EOF
(cd "$stage/bundle" && zip -qr "$stage/$asset" .)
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
  XDG_DATA_HOME="$stage/data" sh "$stage/check/install-linux.sh"
  test "$("$stage/data/filesmith/filesmith" --version)" = "filesmith $version"
)
echo "Release files ready in $out"
