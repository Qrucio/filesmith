#!/usr/bin/env bash
# Measure the first visible page, including process startup and IPC. A virtual
# compositor hosts a nested Wayland desktop so we never sample the user's screen.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
bin=$(realpath "${1:-$here/../target/release/filesmith}")
test -x "$bin"
cd "$here/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/home" "$work/runtime"

node --input-type=module - "$work" <<'JS'
import { PDFDocument, rgb } from "pdf-lib";
import fs from "node:fs";
const data = fs.readFileSync("public/samples/scan-pack.pdf");
for (const red of [0,1]) {
  const pdf = await PDFDocument.load(data);
  const pages = Number(process.env.PAGES || pdf.getPageCount());
  if (!Number.isInteger(pages) || pages < pdf.getPageCount() || pages > 100000)
    throw new Error("PAGES must be between 9 and 100000");
  while (pdf.getPageCount() < pages) pdf.addPage();
  pdf.getPage(0).drawRectangle({ x:70, y:350, width:472, height:340, color:rgb(red,0.1,1-red) });
  fs.writeFileSync(process.argv[2] + (red ? "/red.pdf" : "/blue.pdf"), await pdf.save());
}
JS

cd "$work"
# Disable service activation so portals cannot create mounts in our temp home.
sed '/<standard_session_servicedirs/d' /usr/share/dbus-1/session.conf >session.conf
env -i HOME="$work/home" XDG_RUNTIME_DIR="$work/runtime" PATH=/usr/bin:/bin LANG=C.UTF-8 \
    USER="$USER" XDG_SESSION_TYPE=wayland timeout 120 dbus-run-session --config-file="$work/session.conf" -- \
    bash -se -- "$here" "$bin" "${RUNS:-7}" <<'VIRTUAL'
ulimit -c 0
kwin_wayland --virtual --no-lockscreen --no-global-shortcuts --width 1600 --height 1000 -s outside >outer.log 2>&1 &
outer=$!
trap 'for pid in ${inner:-} ${x:-} "$outer"; do kill "$pid" 2>/dev/null || true; done' EXIT
for n in {1..100}; do [ -S "$XDG_RUNTIME_DIR/outside" ] && break; sleep .05; done
test -S "$XDG_RUNTIME_DIR/outside" || { cat outer.log; exit 1; }
WAYLAND_DISPLAY=outside Xwayland -displayfd 3 -noreset -nolisten tcp -geometry 1500x960 3>dnum >x.log 2>&1 &
x=$!
for n in {1..100}; do [ -s dnum ] && break; sleep .05; done
test -s dnum || { cat x.log; exit 1; }
export DISPLAY=":$(cat dnum)"
kwin_wayland --x11-display "$DISPLAY" --no-lockscreen --no-global-shortcuts --width 1480 --height 940 -s private >inner.log 2>&1 &
inner=$!
for n in {1..100}; do [ -S "$XDG_RUNTIME_DIR/private" ] && break; sleep .05; done
test -S "$XDG_RUNTIME_DIR/private" || { cat inner.log; exit 1; }
export WAYLAND_DISPLAY=private
sleep .55
python3 "$1/measure.py" "$2" "$3"
VIRTUAL
