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

Already using v0.1.1? Choose **Update** and then **Restart**. On versions that offer **Update & restart**, choose that to install this release. This version checks every six hours while open and installs future updates in the background when the application folder is writable. Choose **Restart to update** or keep working until your next launch. **Check for updates** in the upper-left menu shows progress or brings back the restart prompt.

**Audio, video and PDF support is included.** FileSmith unpacks its libraries and tools into your user cache during installation or first launch (about 260 MiB). No separate mpv, FFmpeg, OpenH264, Poppler or OpenSSL installation is needed.

Requires a 64-bit Intel or AMD Linux desktop with glibc 2.39 or newer. Runtime notices and corresponding source links are in THIRD-PARTY.txt.
EOF
echo "$url"
