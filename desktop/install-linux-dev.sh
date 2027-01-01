#!/bin/sh
# Install FileSmith Dev side-by-side with stable FileSmith (separate binary, icon,
# desktop ID, state dir, and disabled auto-updater; does not claim file associations).
set -eu
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-"$HOME/.local/share"}
app="$data/filesmith-dev"
id=dev.filesmith.FilesmithDev

if [ -x "./filesmith-dev" ]; then
    bin="./filesmith-dev"
elif [ -x "target/release/filesmith" ]; then
    bin="target/release/filesmith"
elif [ -x "target/debug/filesmith" ]; then
    bin="target/debug/filesmith"
else
    echo "Could not find built filesmith dev binary. Run: cargo build --release --locked --features dev --manifest-path desktop/Cargo.toml" >&2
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
staged=$(mktemp "$app/.filesmith-dev-install-XXXXXXXXXXXX")
trap 'rm -f "$staged"' EXIT
trap 'exit 1' HUP INT TERM
install -m 755 "$bin" "$staged"
mv -f "$staged" "$app/filesmith-dev"
install -m 644 "$samples"/* "$app/samples/"
install -m 644 "$ofl" MEDIA-LICENSES.txt "$app/"
install -m 644 art/app-icon-dev.svg "$data/icons/hicolor/scalable/apps/$id.svg"
install -m 644 art/app-icon-dev.png "$data/icons/hicolor/256x256/apps/$id.png"
entry="$data/applications/$id.desktop"
cat > "$entry" <<ENTRY
[Desktop Entry]
Type=Application
Name=FileSmith Dev
GenericName=File viewer (Dev)
Comment=Side-by-side development build of FileSmith
Exec="$app/filesmith-dev" --files %U
Icon=$id
Terminal=false
Categories=Office;Viewer;Development;
Keywords=PDF;image;video;audio;text;reader;player;dev;
StartupNotify=true
StartupWMClass=$id
ENTRY
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$entry"; fi
if command -v update-desktop-database >/dev/null; then update-desktop-database "$data/applications"; fi
if command -v gtk-update-icon-cache >/dev/null && [ -f "$data/icons/hicolor/index.theme" ]; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor"
fi
if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 --noincremental; fi
echo "Installed FileSmith Dev to $app/filesmith-dev ($entry)"
