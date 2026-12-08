#!/usr/bin/env bash
set -uo pipefail

image=$1
wait=${PULL_RETRY_SECONDS:-10}

docker image inspect "$image" >/dev/null 2>&1 && exit 0
for attempt in 1 2 3; do
  docker pull --quiet "$image" >/dev/null 2>&1 && exit 0
  sleep $((attempt * wait))
done
docker pull --quiet "$image" >/dev/null
