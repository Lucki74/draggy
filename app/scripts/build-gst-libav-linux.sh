#!/usr/bin/env bash
# Builds GStreamer's libav plugin with an LGPL ffmpeg inside it, from the sources in gst-libav-pin-linux.json.
# Ubuntu's package links GPL encoders and 79 libraries; this one only decodes and needs nothing else.
# Usage: build-gst-libav-linux.sh <out dir>
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$1"
out="$(cd "$1" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Each archive is checked against the pin before it is unpacked.
for key in ffmpeg gst-libav; do
  read -r url sha < <(node -p 'const p = require(process.argv[1])[process.argv[2]]; `${p.url} ${p.sha256}`' "$here/gst-libav-pin-linux.json" "$key")
  curl -sSfL --retry 5 --retry-all-errors -o "$work/$key.tar.xz" "$url" \
    || { echo "::error::the $key source could not be downloaded from $url"; exit 1; }
  echo "$sha  $work/$key.tar.xz" | sha256sum -c --quiet \
    || { echo "::error::$url is not the file pinned in gst-libav-pin-linux.json"; exit 1; }
  mkdir "$work/$key"
  tar -xf "$work/$key.tar.xz" -C "$work/$key" --strip-components 1
done

# What phones, cameras and older videos use and GStreamer's own plugins cannot decode.
video=h264,hevc,mpeg4,h263,h263p,flv,msmpeg4v1,msmpeg4v2,msmpeg4v3
audio=aac,aac_latm,ac3,eac3,alac,amrnb,amrwb,mp2float,adpcm_ima_qt,adpcm_ima_wav,adpcm_ms
(
  cd "$work/ffmpeg"
  ./configure --prefix="$work/ffmpeg-out" --disable-gpl --disable-nonfree --disable-everything --disable-autodetect \
    --disable-programs --disable-doc --disable-debug --disable-network --disable-avdevice --enable-static --enable-pic \
    --enable-decoder="$video,$audio" --enable-parser=h264,hevc,h263,mpeg4video,aac,ac3
  make -s -j"$(nproc)" install
)

# Symbolic keeps the plugin on its own ffmpeg when another library in the process brings one too.
PKG_CONFIG_PATH="$work/ffmpeg-out/lib/pkgconfig:${PKG_CONFIG_PATH:-}" \
  LDFLAGS="-Wl,-Bsymbolic -Wl,--exclude-libs,ALL" \
  meson setup "$work/build" "$work/gst-libav" --buildtype release --wrap-mode nodownload -Ddoc=disabled -Dtests=disabled
ninja -C "$work/build"
install -Ds -m 644 "$work/build/ext/libav/libgstlibav.so" "$out/libgstlibav.so"
