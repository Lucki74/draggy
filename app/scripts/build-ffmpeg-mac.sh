#!/usr/bin/env bash
# Builds an LGPL ffmpeg and ffprobe for Apple silicon and Intel from the source pinned in ffmpeg-pin-macos.json.
# Writes vendor/ffmpeg/<tool> (arm64) and <tool>-x64, the names stage-sidecars-mac.sh reads. Usage: build-ffmpeg-mac.sh [out dir]
set -euo pipefail

# The pinned meson runs on Python 3.7 or newer, which Xcode's command line tools include.
python=""
for candidate in python3 python3.14 python3.13 python3.12 python3.11 python3.10 python3.9; do
  if command -v "$candidate" >/dev/null && "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 7))' 2>/dev/null; then
    python="$(command -v "$candidate")"
    break
  fi
done
if [ -z "$python" ]; then
  echo "build-ffmpeg-mac.sh needs Python 3.7 or newer on PATH (Xcode's command line tools include one)" >&2
  exit 1
fi

here="$(cd "$(dirname "$0")" && pwd)"
pin="$here/ffmpeg-pin-macos.json"
out="${1:-$here/../vendor/ffmpeg}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
field() { plutil -extract "$1" raw -o - "$pin"; }

# Each archive is checked against the pin before it is unpacked.
fetch() {
  local key="$1" file got
  file="$work/$(basename "$(field "$key.url")")"
  curl -sSfL -o "$file" "$(field "$key.url")"
  got="$(shasum -a 256 "$file" | cut -d ' ' -f 1)"
  if [ "$got" != "$(field "$key.sha256")" ]; then
    echo "$file sha256 $got does not match the pin" >&2
    exit 1
  fi
  mkdir -p "$work/src/$key"
  case "$file" in
    *.zip) unzip -q "$file" -d "$work/src/$key" ;;
    *) tar -xf "$file" -C "$work/src/$key" --strip-components 1 ;;
  esac
}
for key in source dav1d tools.nasm tools.pkgconf tools.meson tools.ninja; do fetch "$key"; done

export MACOSX_DEPLOYMENT_TARGET=14.0 ZERO_AR_DATE=1
jobs="$(sysctl -n hw.ncpu)"
tools="$work/tools"
mkdir -p "$tools/bin"
(cd "$work/src/tools.nasm" && ./configure -q --prefix="$tools" && make -s -j"$jobs" nasm && cp nasm "$tools/bin/")
(cd "$work/src/tools.pkgconf" && ./configure -q --prefix="$tools" --disable-shared && make -s -j"$jobs" && make -s install)
cp "$work/src/tools.ninja/ninja" "$tools/bin/"
printf '#!/bin/sh\nexec "%s" "%s/meson.py" "$@"\n' "$python" "$work/src/tools.meson" > "$tools/bin/meson"
chmod +x "$tools/bin/meson"
export PATH="$tools/bin:$PATH"

# Video only, as core/crates/media never decodes audio. The raw video demuxers and extract_extradata let
# MPEG program and transport streams name their video codec and hand the decoder its in-band headers.
demuxers=mov,matroska,avi,asf,flv,mpegps,mpegts,ogg,mpegvideo,m4v,h264,hevc,av1,vvc
# Every native video decoder whose codec has a tag in these containers (riff.c, isom_tags.c, matroska.c),
# so files that open on Windows and Linux open here too. dav1d replaces the native, hardware-only AV1 decoder.
decoders=libdav1d,aasc,agm,aic,amv,apv,arbc,asv1,asv2,aura,aura2,avrn,avrp,avui,cavs,cdtoons,cfhd,cinepak
decoders="$decoders,clearvideo,cljr,cllc,cscd,cyuv,dirac,dnxhd,dpx,dvvideo,dxtory,dxv,eightbps,escape130,exr,ffv1,ffvhuff"
decoders="$decoders,fic,flashsv,flashsv2,flic,flv,fmvc,fourxm,fraps,frwu,g2m,gif,h261,h263,h263i,h263p,h264,hap,hevc,hq_hqa"
decoders="$decoders,hqx,huffyuv,hymt,imm4,imm5,imm6,indeo2,indeo3,indeo4,indeo5,jpeg2000,jpegls,kgv1,kmvc,lagarith,lead,loco"
decoders="$decoders,lscr,m101,magicyuv,media100,mimic,mjpeg,mjpegb,mpeg1video,mpeg2video,mpeg4,mpegvideo,msa1,mscc,msmpeg4v1"
decoders="$decoders,msmpeg4v2,msmpeg4v3,msrle,mss1,mss2,msvideo1,mszh,mts2,mv30,mvdv,mvha,mwsc,notchlc,pixlet,png,prores"
decoders="$decoders,prores_raw,prosumer,qdraw,qpeg,qtrle,r10k,r210,rasc,rawvideo,rpza,rscc,rtv1,rv10,rv20,rv30,rv40,rv60"
decoders="$decoders,scpr,screenpresso,sgi,sgirle,sheervideo,smc,snow,sp5x,speedhq,srgc,svq1,svq3,targa,targa_y216,tdsc"
decoders="$decoders,theora,tiff,truemotion1,truemotion2,truemotion2rt,tscc,tscc2,ulti,utvideo,v210,vble,vc1,vc1image,vcr1"
decoders="$decoders,vmix,vmnc,vp3,vp4,vp5,vp6,vp6a,vp6f,vp7,vp8,vp9,vqc,vvc,wcmv,wmv1,wmv2,wmv3,wmv3image,wnv1,xan_wc4,xl"
decoders="$decoders,y41p,ylc,yuv4,zero12v,zerocodec,zlib,zmbv"
parsers=h264,hevc,vvc,vp8,vp9,av1,mpeg4video,mpegvideo,vc1,h263,mjpeg,dnxhd,cavsvideo,dirac,dvd_nav,aac,aac_latm,ac3,mpegaudio,opus,vorbis,flac
filters=scale,format,fps,trim,pad,setsar,setpts,concat,tile

for arch in arm64 x86_64; do
  flags="-arch $arch -mmacosx-version-min=$MACOSX_DEPLOYMENT_TARGET"
  prefix="$work/dav1d-$arch"
  cross="$work/cross-$arch.ini"
  cpu="$arch"
  [ "$arch" = arm64 ] && cpu=aarch64
  cat > "$cross" <<EOF
[binaries]
c = ['cc', '-arch', '$arch']
ar = 'ar'
strip = 'strip'
[built-in options]
c_args = ['-mmacosx-version-min=$MACOSX_DEPLOYMENT_TARGET']
c_link_args = ['-mmacosx-version-min=$MACOSX_DEPLOYMENT_TARGET']
[host_machine]
system = 'darwin'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
EOF
  meson setup "$work/dav1d-build-$arch" "$work/src/dav1d" --cross-file "$cross" --prefix "$prefix" --libdir lib \
    --buildtype release --default-library static --wrap-mode=nodownload \
    -Denable_tools=false -Denable_tests=false -Denable_examples=false
  ninja -C "$work/dav1d-build-$arch" install

  # Each architecture builds in its own copy of the tree, so the configure line holds no build paths.
  # -Wl,-x drops local symbols, whose varying order made the x86_64 UUID differ per build.
  tree="$work/ffmpeg-$arch"
  cp -R "$work/src/source" "$tree"
  (
    cd "$tree"
    PKG_CONFIG_PATH="$prefix/lib/pkgconfig" ./configure \
      --enable-cross-compile --arch="$arch" --target-os=darwin --cc="cc $flags" --extra-ldflags="$flags -Wl,-x" \
      --pkg-config=pkgconf --pkg-config-flags=--static \
      --disable-gpl --disable-nonfree --enable-version3 \
      --disable-everything --disable-autodetect --disable-network --disable-avdevice \
      --disable-doc --disable-ffplay --disable-debug --enable-static --disable-shared \
      --enable-zlib --enable-libdav1d \
      --enable-protocol=file,pipe --enable-demuxer="$demuxers" --enable-decoder="$decoders" \
      --enable-parser="$parsers" --enable-filter="$filters" \
      --enable-encoder=mjpeg,rawvideo --enable-muxer=image2pipe,rawvideo --enable-bsf=extract_extradata
    make -s -j"$jobs" ffmpeg ffprobe
  )
  suffix=""
  [ "$arch" = x86_64 ] && suffix="-x64"
  for tool in ffmpeg ffprobe; do
    cp "$tree/$tool" "$out/$tool$suffix"
    strip "$out/$tool$suffix"
    echo "built $tool $(field version) ($arch)"
  done
done
