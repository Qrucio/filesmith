#!/bin/sh
# Install FileSmith for this user, without modifying system file associations.
# Works from either an extracted release bundle or desktop/ after `npm run desktop:build`.
set -eu
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
app="$data/filesmith"
id=dev.filesmith.Filesmith

if [ -x "./filesmith" ]; then
    bin="./filesmith"
elif [ -x "target/release/filesmith" ]; then
    bin="target/release/filesmith"
else
    echo "Could not find filesmith binary. Build it first or run from an extracted release folder." >&2
    exit 1
fi

if [ -d "./samples" ]; then
    samples="./samples"
else
    samples="../public/samples"
fi

if [ -f "./OFL.txt" ]; then
    ofl="./OFL.txt"
else
    ofl="fonts/OFL.txt"
fi

install -d "$app/samples" "$data/applications" "$data/icons/hicolor/scalable/apps" "$data/icons/hicolor/256x256/apps"
staged=$(mktemp "$app/.filesmith-install-XXXXXXXXXXXX")
trap 'rm -f "$staged"' EXIT
trap 'exit 1' HUP INT TERM
install -m 755 "$bin" "$staged"
# Warm the runtime cache during installation, before replacing a working app.
if [ -f THIRD-PARTY.txt ]; then
    "$staged" --prepare-runtime
fi
mv -f "$staged" "$app/filesmith"
install -m 644 "$samples"/* "$app/samples/"
install -m 644 "$ofl" MEDIA-LICENSES.txt "$app/"
if [ -f THIRD-PARTY.txt ]; then install -m 644 THIRD-PARTY.txt "$app/"; fi
install -m 644 art/app-icon.svg "$data/icons/hicolor/scalable/apps/$id.svg"
install -m 644 art/app-icon.png "$data/icons/hicolor/256x256/apps/$id.png"
entry="$data/applications/$id.desktop"
cat > "$entry" <<ENTRY
[Desktop Entry]
Type=Application
Name=FileSmith
GenericName=File viewer
Comment=Read PDFs and documents, view images and play video and audio
Exec="$app/filesmith" --files %U
MimeType=application/x-bittorrent;x-scheme-handler/magnet;application/pdf;image/jpeg;image/png;image/webp;image/bmp;image/tiff;image/avif;image/heif;video/mp4;video/webm;video/x-matroska;video/quicktime;video/x-msvideo;video/mpeg;audio/flac;audio/x-flac;audio/mpeg;audio/mp4;audio/ogg;audio/x-wav;audio/aac;text/plain;text/markdown;text/html;application/vnd.openxmlformats-officedocument.wordprocessingml.document;
Icon=$id
Terminal=false
Categories=Office;Viewer;
Keywords=PDF;image;video;audio;text;reader;player;
StartupNotify=true
StartupWMClass=$id
ENTRY
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$entry"; fi
if command -v update-desktop-database >/dev/null; then update-desktop-database "$data/applications"; fi
if command -v gtk-update-icon-cache >/dev/null && [ -f "$data/icons/hicolor/index.theme" ]; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor"
fi
if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 --noincremental; fi
echo "Installed FileSmith to $app/filesmith"
