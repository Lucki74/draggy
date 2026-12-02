#!/usr/bin/env bash
# Builds the arm64 kernel Image and initramfs that Virtualization.framework boots the sandbox image with, from the pin.
# Usage: build.sh OUTDIR
set -euo pipefail

out="${1:?usage: build.sh OUTDIR}"

if [ -z "${IN_BUILDER:-}" ]; then
  here="$(cd "$(dirname "$0")" && pwd)"
  pin="$here/../../app/scripts/sandbox-vz-pin.json"
  field() { node -p "$1" "$pin"; }
  mkdir -p "$out"
  # Packages are only downloaded and unpacked, never installed, so the build needs no arm64 host or emulation.
  exec docker run --rm \
    -e IN_BUILDER=1 -e HOST_IDS="$(id -u):$(id -g)" \
    -e SNAPSHOT="$(field 'require(process.argv[1]).snapshot')" -e SUITE="$(field 'require(process.argv[1]).suite')" \
    -e PACKAGES="$(field 'Object.entries(require(process.argv[1]).packages).map(([n, v]) => n + ":arm64=" + v).join(" ")')" \
    -v "$here:/src:ro" -v "$(cd "$out" && pwd):/out" \
    "$(field 'require(process.argv[1]).builder')" bash /src/build.sh /out
fi

# Drivers the boot needs that Debian builds as modules; depmod finds what they depend on.
# crc32c_generic is only a soft dependency of ext4, which modules.dep leaves out.
MODULES="virtio-rng crc32c_generic ext4 virtio_blk vmw_vsock_virtio_transport virtio_net overlay"

debian="http://snapshot.debian.org/archive/debian/$SNAPSHOT"
security="http://snapshot.debian.org/archive/debian-security/$SNAPSHOT"
SOURCE_DATE_EPOCH="$(date -u -d "$(echo "$SNAPSHOT" | sed -E 's/(....)(..)(..)T(..)(..)(..)Z/\1-\2-\3T\4:\5:\6Z/')" +%s)"

rm -f /etc/apt/sources.list.d/*
cat > /etc/apt/sources.list <<EOF
deb $debian $SUITE main
deb $debian $SUITE-updates main
deb $security $SUITE-security main
EOF
dpkg --add-architecture arm64
apt-get -qq -o Acquire::Check-Valid-Until=false -o Acquire::Retries=5 update
DEBIAN_FRONTEND=noninteractive apt-get -qq install -y --no-install-recommends cpio kmod xz-utils >/dev/null

mkdir /tmp/debs /tmp/pkg && chown _apt /tmp/debs && cd /tmp/debs
# shellcheck disable=SC2086
apt-get -qq -o Acquire::Retries=5 download $PACKAGES
for deb in *.deb; do dpkg-deb -x "$deb" /tmp/pkg; done
release="$(ls /tmp/pkg/usr/lib/modules)"
moddir="/tmp/pkg/usr/lib/modules/$release"
depmod -b /tmp/pkg/usr "$release"

# The framework's boot loader takes only an uncompressed arm64 Image, whose header carries "ARMd" at byte 56.
kernel="/tmp/pkg/boot/vmlinuz-$release"
[ "$(dd if="$kernel" bs=1 skip=56 count=4 status=none)" = "ARMd" ] || { echo "$kernel is not a raw arm64 Image" >&2; exit 1; }

order=()
visit() {
  local dep deps
  case " ${order[*]} " in *" $1 "*) return ;; esac
  read -ra deps <<< "$(sed -n "s|^$1: ||p" "$moddir/modules.dep")"
  for dep in "${deps[@]}"; do visit "$dep"; done
  order+=("$1")
}
for name in $MODULES; do
  path="$(grep -o "^[^:]*/$name\.ko\.xz" "$moddir/modules.dep")" || { echo "no module $name in $release" >&2; exit 1; }
  visit "$path"
done

root=/tmp/initramfs
mkdir -p "$root"/{bin,dev,proc,sys,newroot,lib/modules}
cp /tmp/pkg/usr/bin/busybox "$root/bin/busybox"
for path in "${order[@]}"; do
  file="$(basename "$path" .xz)"
  xz -dc "$moddir/$path" > "$root/lib/modules/$file"
  echo "$file" >> "$root/lib/modules/order"
done
cp /src/init /src/udhcpc.script /src/pid1.py "$root/"

# Fixed modes, owners, times, order and inode numbers make the archive depend only on its inputs.
find "$root" -type d -exec chmod 755 {} +
find "$root" -type f -exec chmod 644 {} +
chmod 755 "$root/init" "$root/udhcpc.script" "$root/bin/busybox"
find "$root" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
(cd "$root" && find . | LC_ALL=C sort | cpio -o -H newc --reproducible --owner=0:0 --quiet) | gzip -9 -n > /out/initramfs.cpio.gz
cp "$kernel" /out/Image
chown "$HOST_IDS" /out/Image /out/initramfs.cpio.gz

echo "kernel $release, modules: ${order[*]##*/}"
cd /out && stat -c '%n %s' Image initramfs.cpio.gz && sha256sum Image initramfs.cpio.gz
