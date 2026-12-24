#!/usr/bin/env bash
# Measures one Draggy build on macOS or Linux: unpacked size, and memory and CPU at idle.
#   scripts/measure.sh <executable> [idle seconds]
set -euo pipefail

exe=${1:?usage: measure.sh <executable> [idle seconds]}
idle_seconds=${2:-60}

# macOS starts the web view's processes itself, so they are told apart by not having been there before.
web_views() { pgrep -f 'com.apple.WebKit' 2>/dev/null | sort || true; }

tree() {
  local pid
  for pid in "$@"; do
    echo "$pid"
    # shellcheck disable=SC2046
    tree $(pgrep -P "$pid" || true)
  done
}

all_pids() {
  tree "$app_pid"
  comm -13 <(echo "$web_views_before") <(web_views)
}

cpu_seconds() {
  local pid
  if [ -d /proc/self ]; then
    for pid in $(all_pids); do cat "/proc/$pid/stat" 2>/dev/null || true; done |
      sed 's/^.*) //' | awk -v ticks="$(getconf CLK_TCK)" '{ sum += $12 + $13 } END { printf "%.2f", sum / ticks }'
  else
    for pid in $(all_pids); do ps -o time= -p "$pid" || true; done |
      awk '{ count = split($1, part, ":"); seconds = 0; for (i = 1; i <= count; i++) seconds = seconds * 60 + part[i]; sum += seconds } END { printf "%.2f", sum }'
  fi
}

resident_mb() {
  local pid
  for pid in $(all_pids); do ps -o rss= -p "$pid" || true; done | awk '{ sum += $1 } END { printf "%d", sum / 1024 }'
}

web_views_before=$(web_views)
"$exe" >/dev/null 2>&1 &
app_pid=$!
trap 'kill $(tree "$app_pid") 2>/dev/null || true' EXIT

# Starting up is work, so the idle clock starts once it has settled.
sleep 15
cpu_before=$(cpu_seconds)
sleep "$idle_seconds"
cpu_after=$(cpu_seconds)

echo "Unpacked KB: $(du -sk "$(dirname "$exe")" | cut -f1)"
echo "Processes: $(all_pids | wc -l | tr -d ' ')"
echo "Resident MB: $(resident_mb)"
echo "Idle CPU percent: $(awk -v before="$cpu_before" -v after="$cpu_after" -v seconds="$idle_seconds" 'BEGIN { printf "%.2f", (after - before) / seconds * 100 }')"
