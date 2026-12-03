#!/usr/bin/env bash
set -euo pipefail

left=$(docker ps --all --quiet --filter label=org.testcontainers.managed-by=testcontainers)
[ -n "$left" ] || exit 0
count=$(printf '%s\n' "$left" | wc -l | tr -d ' ')
if pgrep -f '^([^ ]*/)?cargo test|^[^ ]*/target/(debug|release)/[^ ]+' >/dev/null; then
  echo "verify: $count test containers stay, because a test run is going" >&2
  exit 0
fi
docker rm --force --volumes $left >/dev/null
echo "verify: removed $count test containers that an earlier run left behind" >&2
