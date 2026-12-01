#!/usr/bin/env bash
# Builds the sandbox guest root filesystem for one architecture from the pin, as a zstd tarball named in the pin.
# Usage: build.sh amd64|arm64 OUTDIR
set -euo pipefail

arch="${1:?usage: build.sh amd64|arm64 OUTDIR}"
out="${2:?usage: build.sh amd64|arm64 OUTDIR}"
case "$arch" in amd64 | arm64) ;; *) echo "unknown architecture $arch" >&2; exit 1 ;; esac

if [ -z "${IN_BUILDER:-}" ]; then
  here="$(cd "$(dirname "$0")" && pwd)"
  pin="$here/../../app/scripts/sandbox-image-pin.json"
  field() { node -p "[].concat(require(process.argv[1]).$1).join(',')" "$pin"; }
  mkdir -p "$out"
  # mmdebstrap and its apt come from the pinned snapshot inside a pinned image, so every host builds with the same tools.
  # Root mode needs mounts, hence --privileged; the host only provides Docker.
  exec docker run --rm --privileged \
    -e IN_BUILDER=1 -e HOST_IDS="$(id -u):$(id -g)" \
    -e SNAPSHOT="$(field snapshot)" -e SUITE="$(field suite)" -e PACKAGES="$(field packages)" \
    -v "$here/build.sh:/build.sh:ro" -v "$(cd "$out" && pwd):/out" \
    "$(field builder)" bash /build.sh "$arch" /out
fi

debian="http://snapshot.debian.org/archive/debian/$SNAPSHOT"
security="http://snapshot.debian.org/archive/debian-security/$SNAPSHOT"
SOURCE_DATE_EPOCH="$(date -u -d "$(echo "$SNAPSHOT" | sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3T\4:\5:\6Z/')" +%s)"
export SOURCE_DATE_EPOCH

rm -f /etc/apt/sources.list.d/*
echo "deb $debian $SUITE main" > /etc/apt/sources.list
apt-get -qq -o Acquire::Check-Valid-Until=false update
apt-get -qq install -y --no-install-recommends mmdebstrap zstd >/dev/null

# Snapshot Release files expire, so apt in the guest keeps ignoring Valid-Until.
# The dpkg excludes stay in the guest too, so later installs skip docs and translations as well.
# mmdebstrap copies the builder's hostname and resolv.conf into the guest; the VM backend provides both.
# shellcheck disable=SC2016 # $1 is the guest root, expanded by mmdebstrap
mmdebstrap --mode=root --variant=apt --architectures="$arch" --include="$PACKAGES" \
  --aptopt='Acquire::Check-Valid-Until "false"' --aptopt='Acquire::Retries "5"' \
  --dpkgopt='path-exclude=/usr/share/man/*' --dpkgopt='path-exclude=/usr/share/info/*' \
  --dpkgopt='path-exclude=/usr/share/locale/*' --dpkgopt='path-exclude=/usr/share/doc/*' \
  --dpkgopt='path-include=/usr/share/doc/*/copyright' \
  --customize-hook='find "$1/var/log" -type f -delete' \
  --customize-hook='rm -f "$1/etc/hostname" "$1/etc/resolv.conf"' \
  "$SUITE" /tmp/rootfs.tar \
  "deb $debian $SUITE main" "deb $debian $SUITE-updates main" "deb $security $SUITE-security main"

name="draggy-sandbox-$SUITE-${SNAPSHOT%%T*}-$arch.tar.zst"
zstd -q -19 -T0 -f /tmp/rootfs.tar -o "/out/$name"
chown "$HOST_IDS" "/out/$name"
echo "$name unpacked $(stat -c %s /tmp/rootfs.tar) compressed $(stat -c %s "/out/$name")"
sha256sum "/out/$name"
