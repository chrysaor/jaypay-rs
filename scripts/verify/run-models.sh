#!/bin/sh
set -eu

jobs=${MODEL_JOBS-2}
case "$jobs" in
  1|2) ;;
  *) echo "models: MODEL_JOBS must be 1 or 2" >&2; exit 1 ;;
esac

printf '%s\0' */*/ | xargs -0 -n 1 -P "$jobs" sh -c '
  cd "$1" || exit 1
  tmp="${TMPDIR:-/tmp}/tlc/${1%/}"
  mkdir -p "$tmp" || exit 1
  java -XX:+UseParallelGC -Xmx960m -Djava.io.tmpdir="$tmp" -cp /tla2tools.jar tlc2.TLC \
    -workers 1 -deadlock -metadir "$tmp/states" "$(cat module)" >log.txt 2>&1 || true
' model
