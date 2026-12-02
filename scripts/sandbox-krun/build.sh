#!/usr/bin/env bash
# Builds libkrun and libkrunfw for one architecture from the pin, as a zstd tarball of both libraries and their licences,
# plus a zstd tarball of every source the build used, which the same release carries for the LGPL and GPL.
# Usage: build.sh amd64|arm64 OUTDIR
set -euo pipefail

arch="${1:?usage: build.sh amd64|arm64 OUTDIR}"
out="${2:?usage: build.sh amd64|arm64 OUTDIR}"
case "$arch" in amd64 | arm64) ;; *) echo "unknown architecture $arch" >&2; exit 1 ;; esac

if [ -z "${IN_BUILDER:-}" ]; then
  here="$(cd "$(dirname "$0")" && pwd)"
  pin="$here/../../app/scripts/sandbox-krun-pin.json"
  field() { node -p "require(process.argv[1]).$1" "$pin"; }
  mkdir -p "$out"
  # The compilers come from a pinned image and the snapshot, so every host builds with the same tools.
  exec docker run --rm \
    -e IN_BUILDER=1 -e HOST_IDS="$(id -u):$(id -g)" -e SNAPSHOT="$(field snapshot)" \
    -e KRUN_VERSION="$(field libkrun.version)" -e KRUN_COMMIT="$(field libkrun.commit)" \
    -e KRUNFW_VERSION="$(field libkrunfw.version)" -e KRUNFW_COMMIT="$(field libkrunfw.commit)" \
    -e KERNEL_URL="$(field kernel.url)" -e KERNEL_SHA256="$(field kernel.sha256)" \
    -v "$here/build.sh:/build.sh:ro" -v "$(cd "$out" && pwd):/out" \
    "$(field builder)" bash /build.sh "$arch" /out
fi

case "$(uname -m)-$arch" in x86_64-amd64 | aarch64-arm64) ;; *) echo "build $arch on a $arch machine" >&2; exit 1 ;; esac
SOURCE_DATE_EPOCH="$(date -u -d "$(echo "$SNAPSHOT" | sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3T\4:\5:\6Z/')" +%s)"
export SOURCE_DATE_EPOCH

rm -f /etc/apt/sources.list.d/*
echo "deb http://snapshot.debian.org/archive/debian/$SNAPSHOT trixie main" > /etc/apt/sources.list
export DEBIAN_FRONTEND=noninteractive
apt-get -qq -o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 update
apt-get -qq install -y --no-install-recommends \
  bc bison flex cpio xz-utils libelf-dev libc6-dev make gcc python3 python3-pyelftools patchelf libclang-dev git curl ca-certificates zstd >/dev/null

fetch() { git init -q "$1" && git -C "$1" fetch -q --depth 1 "$2" "$3" && git -C "$1" checkout -q FETCH_HEAD; }
fetch /src/libkrun https://github.com/containers/libkrun "$KRUN_COMMIT"
fetch /src/libkrunfw https://github.com/containers/libkrunfw "$KRUNFW_COMMIT"

# The libkrunfw Makefile downloads the kernel itself; placing the checked tarball where it looks skips that.
cd /src/libkrunfw
tarball="tarballs/$(basename "$KERNEL_URL")"
mkdir -p tarballs
curl -fsSL --retry 5 -o "$tarball" "$KERNEL_URL"
echo "$KERNEL_SHA256  $tarball" | sha256sum -c --quiet

cd /src
cp /build.sh build.sh
cat > SOURCES.txt <<EOF
Sources of draggy-krun-$KRUN_VERSION-$KRUNFW_VERSION, built by build.sh from the Draggy repository.
libkrun/: https://github.com/containers/libkrun commit $KRUN_COMMIT
libkrunfw/: https://github.com/containers/libkrunfw commit $KRUNFW_COMMIT, with its kernel configs and patches
libkrunfw/$tarball: $KERNEL_URL sha256 $KERNEL_SHA256
EOF
src="draggy-krun-src-$KRUN_VERSION-$KRUNFW_VERSION"
tar --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner --exclude=.git \
  --pax-option=exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime --transform="s,^,$src/," \
  -cf /tmp/src.tar SOURCES.txt build.sh libkrun libkrunfw
zstd -q -19 -T0 -f /tmp/src.tar -o "/out/$src.tar.zst"
chown "$HOST_IDS" "/out/$src.tar.zst"

cd /src/libkrunfw
make -j"$(nproc)" >/dev/null

# Only virtio-fs, vsock, block and net; GPU and sound would link virglrenderer and PipeWire into the app.
cd /src/libkrun
cargo fetch --locked -q
CARGO_NET_OFFLINE=true make BLK=1 NET=1 >/dev/null

stage=/tmp/stage
mkdir -p "$stage"
cp "target/release/libkrun.so.$KRUN_VERSION" "$stage/libkrun.so.1"
cp "/src/libkrunfw/libkrunfw.so.$KRUNFW_VERSION" "$stage/libkrunfw.so.5"
strip --strip-all "$stage/libkrun.so.1" "$stage/libkrunfw.so.5"
cp LICENSE "$stage/LICENSE-libkrun-Apache-2.0"
cp /src/libkrunfw/LICENSE-LGPL-2.1-only "$stage/LICENSE-libkrunfw-LGPL-2.1-only"
cp /src/libkrunfw/LICENSE-GPL-2.0-only "$stage/LICENSE-linux-GPL-2.0-only"

name="draggy-krun-$KRUN_VERSION-$KRUNFW_VERSION-$arch.tar.zst"
tar -C "$stage" --sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner \
  --pax-option=exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime -cf /tmp/krun.tar .
zstd -q -19 -T0 -f /tmp/krun.tar -o "/out/$name"
chown "$HOST_IDS" "/out/$name"
ls -l "$stage"
echo "$name compressed $(stat -c %s "/out/$name")"
sha256sum "/out/$name" "/out/$src.tar.zst"
