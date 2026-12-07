#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
pin="$here/sandbox-krun-pin.json"
field() { node -p "require(process.argv[1]).$1" "$pin"; }
sha() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1; }
file="$(field amd64.file)"
sum="$(field amd64.sha256)"
dest="$here/../vendor/krun/$file"
mkdir -p "$here/../vendor/krun"
if [ -f "$dest" ] && [ "$(sha "$dest")" = "$sum" ]; then
  echo "kept $file"
  exit 0
fi
releases="https://github.com/Lucki74/draggy/releases"
legacy_release="sandbox-krun-$(field libkrun.version)-$(field libkrunfw.version)"
for url in "$releases/latest/download/$file" "$releases/download/$legacy_release/$file"; do
  if curl -sSfL -o "$dest" "$url" && [ "$(sha "$dest")" = "$sum" ]; then
    echo "fetched $file"
    exit 0
  fi
done
rm -f "$dest"
echo "no $file with sha256 $sum in the newest build release or $legacy_release" >&2
exit 1
