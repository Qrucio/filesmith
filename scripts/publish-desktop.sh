#!/usr/bin/env bash
# Publish only an already tagged, tested bundle. Never overwrite live assets.
set -euo pipefail
cd "$(dirname "$0")/.."
tag="v$(awk -F'"' '/^version = /{print $2; exit}' desktop/Cargo.toml)"
test "${1:?Expected a release tag}" = "$tag"
test "$(git rev-parse "$tag^{commit}")" = "$(git rev-parse HEAD)"
cd "dist-release/$tag"
asset="filesmith-$tag-linux-x86_64.zip"
sha256sum -c SHA256SUMS.txt
repo=Qrucio/filesmith
url="https://github.com/$repo/releases/download/$tag/$asset"
flags=(--latest)
if [[ $tag == *-* ]]; then flags=(--prerelease); fi
gh release create "$tag" "$asset" latest.json SHA256SUMS.txt --verify-tag \
  --repo "$repo" --title "FileSmith $tag for Linux" "${flags[@]}" \
  --notes-file - <<EOF
[**Download FileSmith for Linux x86_64**]($url)

Extract the ZIP, open a terminal in the extracted folder and run \`sh install-linux.sh\`. Open FileSmith from the applications menu. You can also run \`./filesmith\` directly.

FileSmith checks for updates automatically on startup, at most once every six hours. Choose **Update** and then **Restart** to install a new version. You can also choose **Check for updates…** in the Open menu.

Requires a 64-bit Intel or AMD Linux system with glibc 2.39 or newer and OpenSSL 3. For media playback, install libmpv.so.2. PDF features use Poppler GLib and poppler-utils. FFmpeg provides audio waveforms and fallback decoding.
EOF
echo "$url"
