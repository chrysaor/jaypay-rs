#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
env_file="$root/infra/docker/.env"
keycloak=${E2E_KEYCLOAK_URL:-http://localhost:8092}
run=$(date +%s)$$

staff_setting() { sed -n "s/^STAFF_$1=//p" "$env_file"; }

remove_e2e_accounts() {
  local realm id
  sed -n 's/^KEYCLOAK_ADMIN_PASSWORD=//p' "$env_file" | tr -d '\n' >"$work/keycloak-admin-password"
  if curl -sS --fail --max-time 30 -d grant_type=password -d client_id=admin-cli -d username=admin \
    --data-urlencode "password@$work/keycloak-admin-password" "$keycloak/realms/master/protocol/openid-connect/token" |
    python3 -c 'import json, sys; print("Authorization: Bearer " + json.load(sys.stdin)["access_token"])' >"$work/bearer" 2>/dev/null; then
    for realm in customer partner; do
      for id in $(curl -sS --max-time 30 -G -H @"$work/bearer" --data-urlencode "email=-$run@example.com" -d max=100 \
        "$keycloak/admin/realms/$realm/users" |
        python3 -c 'import json, sys; [print(user["id"]) for user in json.load(sys.stdin) if user.get("email", "").endswith(sys.argv[1])]' "-$run@example.com"); do
        curl -sS -o /dev/null --max-time 30 -X DELETE -H @"$work/bearer" "$keycloak/admin/realms/$realm/users/$id" &&
          echo "e2e: deleted the account $id of the run $run from the realm $realm" ||
          echo "e2e: could not delete the account $id from the realm $realm" >&2
      done
    done
  else
    echo "e2e: the Keycloak admin sign in on $keycloak failed, the accounts ending in -$run@example.com stay in the realms customer and partner" >&2
  fi
  rm -rf "$work"
}

[ -f "$env_file" ] || { echo "e2e: FAILED: $env_file is missing, see infra/docker/.env.example" >&2; exit 1; }
curl -fsS -o /dev/null --max-time 10 "${E2E_WEB_URL:-http://localhost:8090}/" ||
  { echo "e2e: FAILED: the web site does not answer, run make up first" >&2; exit 1; }

if [ -z "${E2E_SHOP_URL:-}" ]; then
  python3 "$root/scripts/stack/shop_key.py" issue &&
    (cd "$root/infra/docker" && docker compose up -d --wait shop-server) &&
    python3 "$root/scripts/stack/shop_key.py" retire ||
    { echo "e2e: FAILED: the demo shop got no API key, see make shop-key" >&2; exit 1; }
fi

work=$(mktemp -d)
trap remove_e2e_accounts EXIT
cd "$root/frontend"
npx --no-install playwright install ${CI:+--with-deps} chromium
E2E_RUN=$run E2E_STAFF_USERNAME=$(staff_setting VIEWER_USERNAME) E2E_STAFF_PASSWORD=$(staff_setting VIEWER_PASSWORD) \
  E2E_OPERATOR_USERNAME=$(staff_setting OPERATOR_USERNAME) E2E_OPERATOR_PASSWORD=$(staff_setting OPERATOR_PASSWORD) \
  npx --no-install playwright test --config e2e/playwright.config.ts "$@"
