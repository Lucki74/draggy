#!/usr/bin/env bash
# Builds the sandbox guest root filesystem for one architecture and tier from the pin, as a zstd tarball and a zstd ext4 disk.
# Usage: build.sh amd64|arm64 OUTDIR [minimal|standard|full]
set -euo pipefail

usage="usage: build.sh amd64|arm64 OUTDIR [minimal|standard|full]"
arch="${1:?$usage}"
out="${2:?$usage}"
tier="${3:-minimal}"
case "$arch" in amd64 | arm64) ;; *) echo "unknown architecture $arch" >&2; exit 1 ;; esac
case "$tier" in minimal | standard | full) ;; *) echo "unknown tier $tier" >&2; exit 1 ;; esac

if [ -z "${IN_BUILDER:-}" ]; then
  here="$(cd "$(dirname "$0")" && pwd)"
  pin="$here/../../app/scripts/sandbox-image-pin.json"
  field() { node -p "[].concat(require(process.argv[1]).$1).join(',')" "$pin"; }
  # The manifest the model reads to know what the guest has; Minimal has none, so its bytes stay those of its pin.
  tools="$(node -p "const p = require(process.argv[1]); JSON.stringify({ tier: process.argv[2], snapshot: p.snapshot, packages: [...p.tiers[process.argv[2]].packages].sort() }, null, 2)" "$pin" "$tier")"
  mkdir -p "$out"
  # mmdebstrap and its apt come from the pinned snapshot inside a pinned image, so every host builds with the same tools.
  # Root mode needs mounts, hence --privileged; the host only provides Docker.
  exec docker run --rm --privileged \
    -e IN_BUILDER=1 -e HOST_IDS="$(id -u):$(id -g)" \
    -e SNAPSHOT="$(field snapshot)" -e SUITE="$(field suite)" -e PACKAGES="$(field "tiers.$tier.packages")" \
    -e TOOLS_JSON="$tools" \
    -e NODE_URL="https://nodejs.org/dist/$(field node.version)/$(field "node.$arch.file")" -e NODE_SHA256="$(field "node.$arch.sha256")" \
    -v "$here/build.sh:/build.sh:ro" -v "$(cd "$out" && pwd):/out" \
    "$(field builder)" bash /build.sh "$arch" /out "$tier"
fi

debian="http://snapshot.debian.org/archive/debian/$SNAPSHOT"
security="http://snapshot.debian.org/archive/debian-security/$SNAPSHOT"
SOURCE_DATE_EPOCH="$(date -u -d "$(echo "$SNAPSHOT" | sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3T\4:\5:\6Z/')" +%s)"
export SOURCE_DATE_EPOCH

rm -f /etc/apt/sources.list.d/*
echo "deb $debian $SUITE main" > /etc/apt/sources.list
apt-get -qq -o Acquire::Check-Valid-Until=false update
# mmdebstrap needs arch-test to build for an architecture other than the builder's, as through binfmt and qemu.
apt-get -qq install -y --no-install-recommends mmdebstrap arch-test zstd e2fsprogs libarchive13t64 curl ca-certificates xz-utils >/dev/null

# trixie's nodejs is 20, which cannot run TypeScript, so the official build goes in /usr/local and comes first on PATH.
curl -fsSL --retry 5 "$NODE_URL" -o /tmp/node.tar.xz
echo "$NODE_SHA256  /tmp/node.tar.xz" | sha256sum -c --quiet

# Snapshot Release files expire, so the guest's apt ignores Valid-Until; the dpkg excludes also stay for later installs.
# mmdebstrap copies the builder's hostname and resolv.conf into the guest; the VM backend provides both.
tier_hooks=()
if [ "$tier" != minimal ]; then
  tier_hooks+=(--customize-hook='printf "%s\n" "$TOOLS_JSON" > "$1/etc/draggy-tools.json"')
fi
mmdebstrap --mode=root --variant=apt --architectures="$arch" --include="$PACKAGES" \
  --aptopt='Acquire::Check-Valid-Until "false"' --aptopt='Acquire::Retries "5"' \
  --dpkgopt='path-exclude=/usr/share/man/*' --dpkgopt='path-exclude=/usr/share/info/*' \
  --dpkgopt='path-exclude=/usr/share/locale/*' --dpkgopt='path-exclude=/usr/share/doc/*' \
  --dpkgopt='path-include=/usr/share/doc/*/copyright' \
  --customize-hook="find \"\$1/var/log\" -type f -delete" \
  --customize-hook="rm -f \"\$1/etc/hostname\" \"\$1/etc/resolv.conf\"" \
  --customize-hook='tar -xJf /tmp/node.tar.xz -C "$1/usr/local" --strip-components=1 --no-same-owner --exclude="*/CHANGELOG.md" --exclude="*/README.md"' \
  "${tier_hooks[@]}" \
  "$SUITE" /tmp/rootfs.tar \
  "deb $debian $SUITE main" "deb $debian $SUITE-updates main" "deb $security $SUITE-security main"

# Minimal keeps the name it had before tiers, so its pinned files stay the same.
if [ "$tier" = minimal ]; then
  base="draggy-sandbox-$SUITE-${SNAPSHOT%%T*}-$arch"
else
  base="draggy-sandbox-$tier-$SUITE-${SNAPSHOT%%T*}-$arch"
fi
# A fixed UUID and hash seed plus SOURCE_DATE_EPOCH make the disk reproducible; the features are trixie's ext4 defaults, which both VM kernels read.
# libarchive refuses UTF-8 path names under the builder's default POSIX locale.
uuid=6d8f2a4e-1b3c-4e5f-9a7b-8c0d2e4f6a1b
LC_ALL=C.UTF-8 mke2fs -q -t ext4 -U "$uuid" -E hash_seed="$uuid" -d /tmp/rootfs.tar /tmp/root.ext4 8G

zstd -q -19 -T0 -f /tmp/rootfs.tar -o "/out/$base.tar.zst"
zstd -q -19 -T0 -f /tmp/root.ext4 -o "/out/$base.ext4.zst"
chown "$HOST_IDS" "/out/$base.tar.zst" "/out/$base.ext4.zst"
echo "$base.tar.zst unpacked $(stat -c %s /tmp/rootfs.tar) compressed $(stat -c %s "/out/$base.tar.zst")"
echo "$base.ext4.zst used $(du -B1 /tmp/root.ext4 | cut -f1) of $(stat -c %s /tmp/root.ext4) compressed $(stat -c %s "/out/$base.ext4.zst")"
sha256sum "/out/$base.tar.zst" "/out/$base.ext4.zst"
