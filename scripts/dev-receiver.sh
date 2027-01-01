#!/usr/bin/env bash
# Installed once on Fedora. No inbound listener, repo, Rust or agent required.
set -euo pipefail
config="${XDG_CONFIG_HOME:-$HOME/.config}/filesmith-dev-deploy"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
app="$data/filesmith-dev"
bin="$app/filesmith-dev"

if [[ ${1:-} == --install ]]; then
    cd "$(dirname "$0")"
    [[ $2 =~ ^https://[a-zA-Z0-9.-]+\.ts\.net/filesmith-dev$ ]]
    openssl pkey -pubin -in verify.pem -noout
    install -d -m 700 "$config"
    install -d "$units"
    install -m 644 verify.pem "$config/"
    install -m 755 dev-receiver.sh "$config/"
    printf '%s\n' "$2" > "$config/url"
    cat > "$units/filesmith-dev-update.service" <<'SERVICE'
[Unit]
Description=Check for a signed FileSmith Dev build

[Service]
Type=oneshot
ExecStart=%E/filesmith-dev-deploy/dev-receiver.sh
TimeoutStartSec=4min
NoNewPrivileges=yes
UMask=0022
SERVICE
    cat > "$units/filesmith-dev-update.timer" <<'TIMER'
[Unit]
Description=Receive FileSmith Dev updates from the builder

[Timer]
OnActiveSec=3s
OnUnitInactiveSec=20s
AccuracySec=1s

[Install]
WantedBy=timers.target
TIMER
    systemctl --user daemon-reload
    systemctl --user enable --now filesmith-dev-update.timer
    exit
fi

cd "$config"
url=$(<url)
fetch() {
    curl --proto '=https' --fail --silent --show-error --connect-timeout 5 \
        --max-time "$1" --max-filesize "$2" "$url/$3"
}
# A sleeping or disconnected builder is normal. Avoid starting anything else when idle.
offer=$(fetch 8 1024 offer 2>/dev/null) || exit 0
[[ $offer == 'FileSmithDev1 '* ]] || exit 0
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
read -r type expires sha assets ticket signature extra <<< "$offer"
[[ $type == FileSmithDev1 && $expires =~ ^[0-9]{10}$ && $sha =~ ^[0-9a-f]{64}$ &&
   $assets =~ ^[0-9a-f]{64}$ && $ticket =~ ^[0-9a-f]{32}$ && -z $extra ]]
printf '%s' "$type $expires $sha $assets $ticket" > "$tmp/manifest"
printf '%s' "$signature" | base64 -d > "$tmp/signature"
openssl pkeyutl -verify -pubin -inkey verify.pem -rawin -in "$tmp/manifest" \
    -sigfile "$tmp/signature" >/dev/null
now=$(date +%s)
(( now <= expires && expires <= now + 600 )) || exit 0
report() { fetch 8 256 "$ticket/$1" >/dev/null; }
trap 'report failed || true' ERR

digest() { sha256sum "$1" | cut -d" " -f1; }
validate() {
    local libs version
    libs=$(LC_ALL=C ldd "$1")
    if [[ $libs == *"not found"* ]]; then echo "$libs" >&2; return 1; fi
    version=$("$1" --version)
    [[ $version == "filesmith-dev "* ]]
}
refresh=false
if [[ ! -f assets.sha256 || $(<assets.sha256) != "$assets" || ! -x $bin ]]; then
    fetch 90 33554432 "$ticket/assets" > "$tmp/assets.tar.gz"
    test "$(digest "$tmp/assets.tar.gz")" = "$assets"
    tar --no-same-owner -xzf "$tmp/assets.tar.gz" -C "$tmp"
    refresh=true
fi
if [[ ! -x $bin || $(digest "$bin") != "$sha" ]]; then
    fetch 120 209715200 "$ticket/binary" > "$tmp/filesmith.gz"
    gzip -dc "$tmp/filesmith.gz" | head -c 262144001 > "$tmp/filesmith-dev"
    test "$(digest "$tmp/filesmith-dev")" = "$sha"
    chmod 755 "$tmp/filesmith-dev"
    validate "$tmp/filesmith-dev"
    if ! "$refresh"; then
        staged=$(mktemp "$app/.filesmith-dev-install-XXXXXXXXXXXX")
        trap 'rm -rf "$tmp"; rm -f "$staged"' EXIT
        install -m755 "$tmp/filesmith-dev" "$staged"
        mv -fT "$staged" "$bin"
    fi
elif "$refresh"; then
    install -m755 "$bin" "$tmp/filesmith-dev"
fi
if "$refresh"; then
    sh "$tmp/install-linux-dev.sh"
    printf '%s\n' "$assets" > assets.sha256
fi
test "$(digest "$bin")" = "$sha"
validate "$bin"
trap - ERR
report "$sha"
