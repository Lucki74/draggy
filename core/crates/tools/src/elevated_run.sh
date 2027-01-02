# Runs one command as root and ends it when Draggy goes away or the time is up.
# Only the system's own folders, never one that the user's programs can write to.
PATH=/usr/sbin:/usr/bin:/sbin:/bin; export PATH
token=$1 leash=$2 limit=$3 folder=$4 command=$5 until=$6
echo "$token start"
# A password prompt can outlive Draggy. After `until` the leash's number may belong to another program.
kill -0 "$leash" 2>/dev/null || { echo; echo "$token end 1 2"; exit; }
[ "$(date +%s)" -le "$until" ] || { echo; echo "$token end 1 4"; exit; }
cd -- "$folder" 2>&1 || { echo; echo "$token end 1 0"; exit; }
# The output passes through this cat, so that the script can close it whoever still writes there.
# Nobody else can swap a folder in /tmp, as they could in a TMPDIR of their own.
{ pipe=$(mktemp -d /tmp/draggy.XXXXXXXXXX) && mkfifo "$pipe/out"; } 2>&1 || { echo; echo "$token end 1 0"; exit; }
exec 2>/dev/null
cat <"$pipe/out" &
output=$!
exec 3>"$pipe/out"
rm "$pipe/out"; rmdir "$pipe"
# The command gets a process group of its own, so that everything it started can be ended with it.
if command -v setsid >/dev/null; then
  setsid /bin/sh -c "$command" </dev/null >&3 2>&1 3>&- &
else
  set -m
  /bin/sh -c "$command" </dev/null >&3 2>&1 3>&- &
fi
run=$!
exec 3>&-
(
  left=$((limit * 2)) why=2
  while kill -0 "$leash"; do
    # Done. macOS can start this script with the signal of kill ignored, so nobody else could end this loop.
    kill -0 "$run" || kill -0 "-$run" || exit 0
    [ "$left" -gt 0 ] || { why=3; break; }
    left=$((left - 1))
    sleep 0.5
  done
  trap '' TERM
  # Without the --, which the kill of busybox does not know.
  kill -TERM "-$run"
  sleep 1
  kill -KILL "-$run"
  exit "$why"
) >/dev/null &
watch=$!
wait "$run"
code=$?
# What the command left in the background is root's as well, so the run lasts until that has ended too.
while kill -0 "-$run" && kill -0 "$watch"; do sleep 0.2; done
kill "$watch"
wait "$watch"
why=$?
# A program that left the group can hold the output open for good. The rest of it gets two seconds.
tries=20
while [ "$tries" -gt 0 ] && kill -0 "$output"; do tries=$((tries - 1)); sleep 0.1; done
kill -KILL "$output"
wait "$output"
echo
echo "$token end $code $why"
