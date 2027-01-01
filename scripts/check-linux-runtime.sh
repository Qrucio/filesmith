#!/usr/bin/env bash
# Test only the executable that v0.1.1 will extract. Do not expose host tools,
# libraries, caches, network, or any of the other files from the release ZIP.
set -euo pipefail
app=$(realpath "${1:?expected a release executable}")
lib=$(realpath "${2:?expected Ubuntu package root}/usr/lib/x86_64-linux-gnu")
base=$(mktemp -d)
trap 'rm -rf "$base"' EXIT
mkdir "$base/lib" "$base/home"
cp -L "$lib"/{ld-linux-x86-64.so.2,libc.so.6,libm.so.6,libgcc_s.so.1,libpthread.so.0,libdl.so.2,librt.so.1,libresolv.so.2} "$base/lib/"
bwrap --unshare-net --die-with-parent --clearenv --setenv HOME /home/test \
  --setenv PATH /empty --dev /dev --proc /proc --tmpfs /tmp \
  --ro-bind "$base/lib" /lib/x86_64-linux-gnu --symlink lib/x86_64-linux-gnu /lib64 \
  --bind "$base/home" /home/test --ro-bind "$app" /filesmith \
  --chdir /home/test /filesmith --check-runtime
