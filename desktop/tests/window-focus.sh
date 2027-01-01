#!/usr/bin/env bash
# Run after a release build on Linux with Xvfb, Openbox, xprop, xdotool and xmessage.
set -eu
cd "$(dirname "$0")/../.."
bin=$(realpath "${1:-desktop/target/release/filesmith}")
test -x "$bin"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -m 700 "$work/home" "$work/runtime"

# Isolate the session, single-instance socket and window manager from the user's.
sed '/<standard_session_servicedirs/d' /usr/share/dbus-1/session.conf > "$work/session.conf"
env -i HOME="$work/home" XDG_RUNTIME_DIR="$work/runtime" PATH="$PATH" LANG=C.UTF-8 \
    FILESMITH_NO_UPDATE_CHECK=1 XDG_SESSION_TYPE=x11 timeout 30 xvfb-run -a dbus-run-session --config-file="$work/session.conf" -- \
    bash -se -- "$bin" "$PWD/public/samples" <<'TEST'
bin=$1
samples=$2
echo '<openbox_config><theme><animateIconify>no</animateIconify></theme></openbox_config>' > "$HOME/rc.xml"
openbox --config-file "$HOME/rc.xml" >"$HOME/wm.log" 2>&1 &
wm=$!
trap 'kill ${other:-} ${app:-} "$wm" 2>/dev/null || true' EXIT
until xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'; do sleep .05; done
"$bin" --files "$samples/fjord.webp" "$samples/scan-pack.pdf" >"$HOME/app.log" 2>&1 &
app=$!
window=$(xdotool search --sync --onlyvisible --pid "$app" | head -1)
xmessage -title Other "Another application" 2>/dev/null &
other=$!
front=$(xdotool search --sync --onlyvisible --name '^Other$' | head -1)

check_focus() {
    for _ in {1..60}; do
        if [[ $(xdotool getactivewindow 2>/dev/null) == "$window" &&
              $(xdotool getwindowname "$window") == "$1"* ]]; then
            return 0
        fi
        sleep .05
    done
    echo "Expected $1 in the original foreground window" >&2
    exit 1
}

xdotool windowactivate --sync "$front"
"$bin" --files "$samples/ridge-clip.mp4"
check_focus ridge-clip.mp4

# Reopening the current tab must also restore the minimized window.
xdotool windowminimize --sync "$window"
until xprop -id "$window" WM_STATE | grep -q Iconic; do sleep .05; done
xdotool windowactivate --sync "$front"
"$bin" --files "file://$samples/ridge-clip.mp4"
check_focus ridge-clip.mp4

xdotool windowactivate --sync "$front"
gdbus call --session --dest dev.filesmith.Filesmith --object-path /dev/filesmith/Filesmith \
    --method org.freedesktop.Application.Open "['file://$samples/fjord.webp']" "{}" >/dev/null
check_focus fjord.webp
TEST
