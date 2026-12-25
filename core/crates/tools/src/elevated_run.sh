# Runs one command as root and ends it when Draggy goes away or the time is up.
token=$1 leash=$2 limit=$3 folder=$4 command=$5
echo "$token start"
cd -- "$folder" 2>&1 || { echo; echo "$token end 1 0"; exit; }
exec 2>/dev/null
# The command gets a process group of its own, so that everything it started can be ended with it.
if command -v setsid >/dev/null; then
  setsid /bin/sh -c "$command" </dev/null 2>&1 &
else
  set -m
  /bin/sh -c "$command" </dev/null 2>&1 &
fi
run=$!
(
  left=$((limit * 2)) why=2
  while kill -0 "$leash"; do
    [ "$left" -gt 0 ] || { why=3; break; }
    left=$((left - 1))
    sleep 0.5
  done
  trap '' TERM
  kill -s TERM -- "-$run"
  sleep 1
  kill -s KILL -- "-$run"
  exit "$why"
) >/dev/null &
watch=$!
wait "$run"
code=$?
kill "$watch"
wait "$watch"
why=$?
echo
echo "$token end $code $why"
