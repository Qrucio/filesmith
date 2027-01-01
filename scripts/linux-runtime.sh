#!/usr/bin/env bash
# Resolve against one Ubuntu LTS archive even when the build host is newer.
# All package data and downloads are isolated from the host's apt state.
set -euo pipefail
cd "${1:?runtime build directory}"
mkdir -p lists/partial archives/partial root
: > status
for suite in noble noble-updates noble-security; do
  echo "deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://archive.ubuntu.com/ubuntu $suite main universe"
done > noble.list
opts=(-o Dir::Etc::sourcelist="$PWD/noble.list" -o Dir::Etc::sourceparts=-
      -o Dir::State::lists="$PWD/lists" -o Dir::State::status="$PWD/status"
      -o Dir::Cache::archives="$PWD/archives" -o Acquire::Languages=none
      -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= -o Acquire::Retries=3)
apt-get "${opts[@]}" update --error-on=any
apt-get "${opts[@]}" --no-install-recommends -y --download-only install \
  libmpv2 libpoppler-glib8 poppler-utils ffmpeg libssl-dev fonts-dejavu-core
for deb in archives/*.deb; do
  dpkg-deb -x "$deb" root
done
# The preview decoder uses the 2.6 ABI. Noble only provides the older ABI 7.
codec=libopenh264-8_2.6.0+dfsg-2build1_amd64.deb
curl -fsSL --retry 3 "https://archive.ubuntu.com/ubuntu/pool/universe/o/openh264/$codec" -o "$codec"
echo "d16688ca7f341ae906d1be13f40ebac7525e5504859c494b6ccde59a5a66b75378ddbc5ca5cfa71a22ca85df6c63f3c5bc497b6252fb607bd5ac5090f69fd87a  $codec" | sha512sum -c -
dpkg-deb -x "$codec" root
mkdir -p link
ln -sf ../root/usr/lib/x86_64-linux-gnu/libm.so.6 link/libm.so
ln -sf ../root/usr/lib/x86_64-linux-gnu/{libssl.a,libcrypto.a} link/
