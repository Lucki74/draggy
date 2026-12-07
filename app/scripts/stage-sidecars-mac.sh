#!/usr/bin/env bash
# The macOS stage-sidecars.ps1: copies pinned node, then ffmpeg and ffprobe, into src-tauri/binaries under Tauri's target-triple names.
# vendor/ holds the Apple silicon copies as node and <tool>, the Intel copies as node-x64 and <tool>-x64
# (scripts/fetch-sidecars-unix.sh mac for node, scripts/build-ffmpeg-mac.sh for ffmpeg and ffprobe).
# A universal build stages both architectures and a lipo'd universal copy. A debug build may fall back to an unpinned ffmpeg on PATH.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
triple="${TAURI_ENV_TARGET_TRIPLE:-aarch64-apple-darwin}"
case "$triple" in
  aarch64-apple-darwin) arches="aarch64" ;;
  x86_64-apple-darwin) arches="x86_64" ;;
  universal-apple-darwin) arches="aarch64 x86_64" ;;
  *) echo "No macOS pin for $triple" >&2; exit 1 ;;
esac
pin="$here/node-pin-macos.json"
version="$(plutil -extract version raw -o - "$pin")"
vendor="$here/../vendor"
dir="$here/../src-tauri/binaries"
mkdir -p "$dir"
suffix() { if [ "$1" = x86_64 ]; then echo "-x64"; fi; }

for arch in $arches; do
  if [ "$arch" = x86_64 ]; then
    source="$vendor/node/node-x64"
    expected="$(plutil -extract x64.sha256 raw -o - "$pin")"
  else
    source="${1:-$vendor/node/node}"
    expected="$(plutil -extract sha256 raw -o - "$pin")"
  fi
  if [ ! -f "$source" ]; then
    echo "Pinned node missing at $source (expected $version for $arch)" >&2
    exit 1
  fi
  hash="$(shasum -a 256 "$source" | cut -d ' ' -f 1)"
  if [ "$hash" != "$expected" ]; then
    echo "node sha256 $hash does not match pin $version $expected ($arch)" >&2
    exit 1
  fi
  cp -f "$source" "$dir/node-$arch-apple-darwin"
  echo "staged node $version ($arch)"

  # build-ffmpeg-mac.sh checks the ffmpeg source against ffmpeg-pin-macos.json.
  for tool in ffmpeg ffprobe; do
    src="$vendor/ffmpeg/$tool$(suffix "$arch")"
    from="vendor/ffmpeg"
    if [ ! -f "$src" ]; then
      if [ "${TAURI_ENV_DEBUG:-}" != "true" ] || [ "$arch" != aarch64 ]; then
        echo "$tool missing at $src; run scripts/build-ffmpeg-mac.sh" >&2
        exit 1
      fi
      src="$(command -v "$tool" || true)"
      from="PATH"
    fi
    if [ -z "$src" ]; then
      echo "$tool missing from vendor/ffmpeg and PATH" >&2
      exit 1
    fi
    cp -f "$src" "$dir/$tool-$arch-apple-darwin"
    chmod u+w "$dir/$tool-$arch-apple-darwin"
    echo "staged $tool from $from ($arch)"
  done

  # The draggy command line tool from core/ (cargo build --release -p draggy-cli --target <arch>-apple-darwin).
  # Only a release needs the real one; a debug build gets an empty stand-in until it is built.
  cli="$here/../../core/target/$arch-apple-darwin/release/draggy"
  if [ -f "$cli" ]; then
    cp -f "$cli" "$dir/draggy-$arch-apple-darwin"
    echo "staged draggy ($arch)"
  elif [ "${TAURI_ENV_DEBUG:-}" = "true" ]; then
    : > "$dir/draggy-$arch-apple-darwin"
    echo "draggy is not built; staged an empty stand-in ($arch)"
  else
    echo "draggy missing at $cli; run cargo build --release -p draggy-cli --target $arch-apple-darwin in core" >&2
    exit 1
  fi
done

if [ "$triple" = universal-apple-darwin ]; then
  for tool in node ffmpeg ffprobe draggy; do
    lipo -create -output "$dir/$tool-universal-apple-darwin" \
      "$dir/$tool-aarch64-apple-darwin" "$dir/$tool-x86_64-apple-darwin"
  done
  echo "staged universal sidecars"
fi

# node goes in Contents/Resources: a program in Contents/MacOS counts as the app and gets its own Dock icon.
case "$triple" in
  universal-apple-darwin) built="$dir/node-universal-apple-darwin" ;;
  *) built="$dir/node-$arches-apple-darwin" ;;
esac
mkdir -p "$dir/node-res"
cp -f "$built" "$dir/node-res/node"

# npm ships with node, so MCP servers install without a system npm. fetch-sidecars-unix.sh unpacks it into vendor/node/npm.
rm -rf "$dir/npm"
if [ -f "$vendor/node/npm/bin/npm-cli.js" ]; then
  cp -R "$vendor/node/npm" "$dir/npm"
  echo "staged npm"
elif [ "${TAURI_ENV_DEBUG:-}" = "true" ]; then
  # The bundle needs the folder; a debug build finds npm on PATH instead.
  mkdir -p "$dir/npm" && : > "$dir/npm/missing"
  echo "npm missing from vendor/node/npm; a debug build uses the one on PATH"
else
  echo "npm missing at $vendor/node/npm; run scripts/fetch-sidecars-unix.sh" >&2
  exit 1
fi

# The VM sandbox launcher, built beforehand by `cargo build --release` in app/sandbox. The Virtualization framework
# refuses it without the entitlement, which only the launcher carries, never the app.
launcher="$here/../sandbox/target/release/draggy-sandbox"
if [ ! -f "$launcher" ]; then
  echo "sandbox launcher missing at $launcher; run cargo build --release in app/sandbox" >&2
  exit 1
fi
# Signing rewrites the file, which rebuilds the app crate, so a launcher already signed with the entitlement is kept.
if codesign --verify "$launcher" 2>/dev/null && codesign -d --entitlements - --xml "$launcher" 2>/dev/null \
  | plutil -convert json -o - - | grep -qF '"com.apple.security.virtualization":true'; then
  echo "the sandbox launcher is already signed"
else
  codesign --force --sign - --entitlements "$here/../sandbox/vz.entitlements" "$launcher"
  echo "signed the sandbox launcher"
fi
