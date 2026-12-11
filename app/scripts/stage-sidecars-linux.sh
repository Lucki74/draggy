#!/usr/bin/env bash
# The Linux stage-sidecars.ps1: copies pinned node, then ffmpeg and ffprobe, into src-tauri/binaries under Tauri's target-triple names,
# and unpacks the pinned libkrun into src-tauri/binaries/krun.
# ffmpeg and ffprobe come from vendor/ffmpeg (scripts/fetch-sidecars-unix.sh linux checks them against ffmpeg-pin-linux.json).
# A debug build (TAURI_ENV_DEBUG=true) may fall back to an unpinned copy on PATH.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
triple="${TAURI_ENV_TARGET_TRIPLE:-x86_64-unknown-linux-gnu}"
if [ "$triple" != "x86_64-unknown-linux-gnu" ]; then
  echo "Only x86_64 Linux is pinned; cannot stage sidecars for $triple" >&2
  exit 1
fi
pin="$here/node-pin-linux.json"
field() { node -p "require(process.argv[1]).$1" "$pin"; }
version="$(field version)"
expected="$(field sha256)"
source="${1:-$here/../vendor/node/node}"
if [ ! -f "$source" ]; then
  echo "Pinned node missing at $source (expected $version from $(field archive))" >&2
  exit 1
fi
hash="$(sha256sum "$source" | cut -d ' ' -f 1)"
if [ "$hash" != "$expected" ]; then
  echo "node sha256 $hash does not match pin $version $expected" >&2
  exit 1
fi
dir="$here/../src-tauri/binaries"
vendor="$here/../vendor"
mkdir -p "$dir"
cp -f "$source" "$dir/node-$triple"
echo "staged node $version"

for tool in ffmpeg ffprobe; do
  src="$here/../vendor/ffmpeg/$tool"
  from="vendor/ffmpeg"
  if [ ! -f "$src" ]; then
    if [ "${TAURI_ENV_DEBUG:-}" != "true" ]; then
      echo "$tool missing at $src; run scripts/fetch-sidecars-unix.sh linux" >&2
      exit 1
    fi
    src="$(command -v "$tool" || true)"
    from="PATH"
  fi
  if [ -z "$src" ]; then
    echo "$tool missing from vendor/ffmpeg and PATH" >&2
    exit 1
  fi
  cp -f "$src" "$dir/$tool-$triple"
  chmod u+w "$dir/$tool-$triple"
  echo "staged $tool from $from"
done

# The draggy command line tool from core/ (cargo build --release -p draggy-acp), /usr/bin/draggy in the packages.
# Only a release needs the real one; a debug build gets an empty stand-in until it is built.
cli="$here/../../core/target/release/draggy"
if [ -f "$cli" ]; then
  cp -f "$cli" "$dir/draggy-$triple"
  echo "staged draggy"
elif [ "${TAURI_ENV_DEBUG:-}" = "true" ]; then
  : > "$dir/draggy-$triple"
  echo "draggy is not built; staged an empty stand-in"
else
  echo "draggy missing at $cli; run cargo build --release -p draggy-acp in core" >&2
  exit 1
fi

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

# libkrun for the VM sandbox. fetch-sidecars-unix.sh linux puts the pinned tarball in vendor/krun.
krun_pin="$here/sandbox-krun-pin.json"
krun="$vendor/krun/$(node -p "require(process.argv[1]).amd64.file" "$krun_pin")"
rm -rf "$dir/krun" && mkdir -p "$dir/krun"
if [ -f "$krun" ]; then
  hash="$(sha256sum "$krun" | cut -d ' ' -f 1)"
  expected="$(node -p "require(process.argv[1]).amd64.sha256" "$krun_pin")"
  if [ "$hash" != "$expected" ]; then
    echo "$krun sha256 $hash does not match pin $expected" >&2
    exit 1
  fi
  tar --zstd -xf "$krun" -C "$dir/krun"
  echo "staged libkrun"
elif [ "${TAURI_ENV_DEBUG:-}" = "true" ]; then
  # The bundle needs the folder; without libkrun a debug build reports the sandbox as unavailable.
  : > "$dir/krun/missing"
  echo "libkrun missing from vendor/krun; a debug build runs no VM"
else
  echo "libkrun missing at $krun; run scripts/fetch-sidecars-unix.sh linux" >&2
  exit 1
fi
