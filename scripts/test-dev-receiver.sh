#!/usr/bin/env bash
# Local test with disposable keys and a file-backed stand-in for private HTTPS.
set -euo pipefail
receiver=$(realpath "$(dirname "$0")/dev-receiver.sh")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" PATH="$tmp:$PATH" FIXTURE="$tmp"
config="$XDG_CONFIG_HOME/filesmith-dev-deploy"
bin="$XDG_DATA_HOME/filesmith-dev/filesmith-dev"
mkdir -p "$config" "$(dirname "$bin")"
cd "$tmp"
cat > curl <<'CURL'
#!/usr/bin/env bash
name=${!#}
case ${name##*/} in
    offer) cat "$FIXTURE/offer" ;;
    binary) cat "$FIXTURE/binary" ;;
    *) echo "${name##*/}" > "$FIXTURE/result" ;;
esac
CURL
chmod +x curl
openssl genpkey -algorithm ED25519 -out test.pem
openssl pkey -in test.pem -pubout -out "$config/verify.pem"
echo https://example.invalid > "$config/url"
assets=$(printf '%064d' 0)
echo "$assets" > "$config/assets.sha256"
cp /usr/bin/true "$bin"
echo '#include <stdio.h>
int main(void) { puts("filesmith-dev 0.0.1"); }' | cc -x c - -o dev

offer() {
    gzip -c "$1" > binary
    sha=$(sha256sum "$1" | cut -d' ' -f1)
    printf 'FileSmithDev1 %s %s %s %032d' "$(( $(date +%s) + 300 ))" "$sha" "$assets" 1 > manifest
    signature=$(openssl pkeyutl -sign -inkey test.pem -rawin -in manifest | base64 -w0)
    echo "$(cat manifest) $signature" > offer
}
reject() {
    if "$receiver" > log 2>&1; then echo "Unexpected acceptance of $1" >&2; exit 1; fi
    cmp /usr/bin/true "$bin"
}
offer dev
sed -i "s/$sha/$assets/" offer
reject 'tampered manifest'
offer dev
gzip -c /usr/bin/false > binary
reject 'wrong binary digest'
offer /usr/bin/false
reject 'non-Dev executable'
offer dev
"$receiver"
cmp dev "$bin"
test "$(<result)" = "$sha"
# Repeat with no download available. A matching installation should be acknowledged.
mv binary unavailable
echo pending > result
"$receiver"
test "$(<result)" = "$sha"
echo 'Dev receiver checks passed'
