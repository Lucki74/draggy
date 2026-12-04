#!/usr/bin/env bash
# Fetches the pinned node with its npm, and on Linux ffmpeg and ffprobe, into vendor/ and checks every SHA-256.
# macOS ffmpeg is built from source by build-ffmpeg-mac.sh instead.
# Usage: fetch-sidecars-unix.sh mac|linux
# mac writes the Apple silicon node as vendor/node/node and the Intel one as vendor/node/node-x64.
set -euo pipefail

os="${1:?usage: fetch-sidecars-unix.sh mac|linux}"
here="$(cd "$(dirname "$0")" && pwd)"
vendor="$here/../vendor"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1; }
check() {
  local got
  got="$(sha "$1")"
  if [ "$got" != "$2" ]; then
    echo "$1 sha256 $got does not match pin $2" >&2
    exit 1
  fi
}
field() { node -p "require(process.argv[1]).$2" "$1"; }

case "$os" in
  mac) node_pin="$here/node-pin-macos.json"; ffmpeg_pin=""; arches="arm64 x64" ;;
  linux) node_pin="$here/node-pin-linux.json"; ffmpeg_pin="$here/ffmpeg-pin-linux.json"; arches="x64" ;;
  *) echo "unknown system $os" >&2; exit 1 ;;
esac
mkdir -p "$vendor/node" "$vendor/ffmpeg"
# npm is replaced on every run so it follows a node pin change.
rm -rf "$vendor/node/npm"
version="$(field "$node_pin" version)"

for arch in $arches; do
  # The node pin keeps the native archive at the top level and other architectures under their own key.
  if [ "$os" = mac ] && [ "$arch" = x64 ]; then key="x64."; suffix="-x64"; else key=""; suffix=""; fi
  archive="$(field "$node_pin" "${key}archive")"
  curl -sSfL -o "$work/$archive" "https://nodejs.org/dist/$version/$archive"
  check "$work/$archive" "$(field "$node_pin" "${key}archiveSha256")"
  tar -xf "$work/$archive" -C "$work"
  cp "$work/${archive%.tar.*}/bin/node" "$vendor/node/node$suffix"
  check "$vendor/node/node$suffix" "$(field "$node_pin" "${key}sha256")"
  echo "fetched node $version ($arch)"
  # npm is plain JavaScript, so one copy serves every architecture.
  if [ ! -f "$vendor/node/npm/bin/npm-cli.js" ]; then
    cp -R "$work/${archive%.tar.*}/lib/node_modules/npm" "$vendor/node/npm"
    echo "fetched npm from node $version"
  fi

  [ -n "$ffmpeg_pin" ] || continue
  for tool in ffmpeg ffprobe; do
    url="$(field "$ffmpeg_pin" "$arch.$tool.url")"
    # The Linux pin names one tarball holding both, fetched once.
    archive="$work/$arch-$(basename "$url")"
    [ -f "$archive" ] || curl -sSfL -o "$archive" "$url"
    check "$archive" "$(field "$ffmpeg_pin" "$arch.$tool.sha256")"
    rm -rf "$work/unzip" && mkdir "$work/unzip"
    case "$archive" in
      *.zip) unzip -q "$archive" -d "$work/unzip" ;;
      *) tar -xf "$archive" -C "$work/unzip" ;;
    esac
    found="$(find "$work/unzip" -type f -name "$tool" | head -1)"
    if [ -z "$found" ]; then
      echo "$tool missing from $(field "$ffmpeg_pin" "$arch.$tool.url")" >&2
      exit 1
    fi
    cp "$found" "$vendor/ffmpeg/$tool$suffix"
    chmod 755 "$vendor/ffmpeg/$tool$suffix"
    echo "fetched $tool $(field "$ffmpeg_pin" version) ($arch)"
  done
done

# libkrun for the Linux VM sandbox, from the release sandbox-krun.yml publishes. stage-sidecars-linux.sh unpacks it.
if [ "$os" = linux ]; then
  krun_pin="$here/sandbox-krun-pin.json"
  file="$(field "$krun_pin" amd64.file)"
  tag="sandbox-krun-$(field "$krun_pin" libkrun.version)-$(field "$krun_pin" libkrunfw.version)"
  mkdir -p "$vendor/krun"
  curl -sSfL -o "$vendor/krun/$file" "https://github.com/Lucki74/draggy/releases/download/$tag/$file"
  check "$vendor/krun/$file" "$(field "$krun_pin" amd64.sha256)"
  echo "fetched $file"
fi
