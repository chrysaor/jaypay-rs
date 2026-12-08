#!/usr/bin/env bash
set -euo pipefail

deadline=$((SECONDS + ${GATEWAY_WAIT_SECONDS:-120}))
for site in "${SMOKE_WEB_URL:-http://localhost:8090}" "${SMOKE_ADMIN_URL:-http://localhost:8091}" "${SMOKE_PARTNER_URL:-http://localhost:8094}" "${SMOKE_SHOP_URL:-http://localhost:8098}" "${SMOKE_DEVELOPERS_URL:-http://localhost:8099}"; do
  until curl --fail --silent --show-error --output /dev/null --max-time 5 "$site/" 2>/dev/null; do
    if [ "$SECONDS" -ge "$deadline" ]; then
      echo "the gateway does not answer at $site/" >&2
      exit 1
    fi
    sleep 1
  done
done
