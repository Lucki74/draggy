#!/usr/bin/env bash
# Puts the pinned amd64 libkrun tarball in vendor/krun for stage-sidecars-linux.sh. A copy there that matches the pin
# is kept, as the release job's own build is; otherwise it comes from the newest build release.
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
# The release that held it before build releases did; drop it once that release is deleted.
old="sandbox-krun-$(field libkrun.version)-$(field libkrunfw.version)"
for url in "$releases/latest/download/$file" "$releases/download/$old/$file"; do
  if curl -sSfL -o "$dest" "$url" && [ "$(sha "$dest")" = "$sum" ]; then
    echo "fetched $file"
    exit 0
  fi
done
rm -f "$dest"
echo "no $file with sha256 $sum in the newest build release or $old" >&2
exit 1
