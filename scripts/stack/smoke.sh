#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
compose_file="$root/infra/docker/compose.yaml"
env_file=${COMPOSE_ENV_FILES:-$root/infra/docker/.env}
compose=(docker compose -f "$compose_file")
probe=()
claimed=""
web=${SMOKE_WEB_URL:-http://localhost:8090}
admin=${SMOKE_ADMIN_URL:-http://localhost:8091}
partner=${SMOKE_PARTNER_URL:-http://localhost:8094}
settlement=${SMOKE_SETTLEMENT_URL:-http://localhost:8097}
shop=${SMOKE_SHOP_URL-http://localhost:8098}
developers=${SMOKE_DEVELOPERS_URL:-http://localhost:8099}
keycloak=${SMOKE_KEYCLOAK_URL:-http://localhost:8092}
banking=${SMOKE_BANKING_URL:-http://banking-service:8080}
money=${SMOKE_MONEY_URL:-http://money-service:8080}
wallet=${SMOKE_WALLET_URL:-http://wallet-service:8080}
clickhouse=${SMOKE_CLICKHOUSE_URL:-http://localhost:8123}
prometheus=${SMOKE_PROMETHEUS_URL:-http://localhost:9090}
grafana=${SMOKE_GRAFANA_URL:-http://localhost:3030}
vault=${SMOKE_VAULT_URL:-http://localhost:8200}
management_port=9080
stack=${SMOKE_STACK:-compose}
service_name=${SMOKE_SERVICE_NAME:-smoke}
services=(
  membership-service banking-service money-service remittance-service payment-service
  money-aggregation-service money-query-service event-flow-service wallet-service
)
jobs=(money-service-jobs remittance-service-jobs payment-service-jobs wallet-service-jobs)
read -r -a service_urls <<<"${SMOKE_SERVICE_URLS:-$(printf 'http://%s:8080 ' "${services[@]}")}"

work=$(mktemp -d)
smoke_users=()
smoke_customers=()
remove_smoke_users() {
  local id email
  if [ $((${#smoke_users[@]} + ${#smoke_customers[@]})) -gt 0 ] && (keycloak_admin_sign_in) >/dev/null 2>&1; then
    printf 'Authorization: Bearer %s\n' "$(cat "$work/keycloak-admin")" >"$work/bearer"
    for id in ${smoke_users[@]+"${smoke_users[@]}"}; do
      curl -sS -o /dev/null --max-time 30 -X DELETE -H @"$work/bearer" \
        "$keycloak/admin/realms/staff/users/$id" || true
    done
    for email in ${smoke_customers[@]+"${smoke_customers[@]}"}; do
      id=$(curl -sS --max-time 30 -G -H @"$work/bearer" --data-urlencode "email=$email" -d exact=true \
        "$keycloak/admin/realms/customer/users" | python3 -c 'import json, sys; print(json.load(sys.stdin)[0]["id"])' 2>/dev/null) || continue
      curl -sS -o /dev/null --max-time 30 -X DELETE -H @"$work/bearer" \
        "$keycloak/admin/realms/customer/users/$id" || true
    done
  fi
  rm -rf "$work"
}
keep_logs() {
  local target=${SMOKE_LOGS_DIR:-$root/build/stack-logs/smoke-$(date -u +%Y%m%dT%H%M%SZ)}
  [ "$stack" = compose ] || return 0
  python3 "$root/scripts/stack/stack-logs.py" "$target" >&2 || echo "smoke: the logs of the services could not be written to $target" >&2
}
end_smoke() {
  local status=$?
  [ "$status" -eq 0 ] || keep_logs
  remove_smoke_users
}
trap end_smoke EXIT
: >"$work/last"
http_status=000
bearer=""
forged_member=""

log() { echo "smoke: $*"; }
fail() { echo "smoke: FAILED: $*" >&2; exit 1; }
observed() { echo "$*" >"$work/last"; }
response() { { head -c 300 "$work/body" 2>/dev/null || true; cat "$work/curl-error"; } | tr -s '\r\n\t ' ' '; }

hex() { od -An -N"$1" -tx1 /dev/urandom | tr -d ' \n'; }
generated() { printf 'aA1!%s' "$(hex 8)"; }

service_token_file() {
  case "$1" in
    "$banking"/*) printf '%s' "${SMOKE_BANKING_TOKEN_FILE:-}" ;;
    "$money"/*) printf '%s' "${SMOKE_MONEY_TOKEN_FILE:-}" ;;
    "$wallet"/*) printf '%s' "${SMOKE_WALLET_TOKEN_FILE:-}" ;;
  esac
}

call() {
  local method=$1 url=$2 trace=$3 body=${4:-} type=${5:-application/json} token_file
  local args=(-sS --path-as-is -o "$work/body" -w '%{http_code}' --max-time 90 -X "$method" -H "traceparent: 00-$trace-$(hex 8)-01" -H "X-JayPay-Service: $service_name")
  token_file=$(service_token_file "$url")
  if [ -n "$token_file" ]; then
    printf 'X-JayPay-Service-Token: %s\n' "$(tr -d '\n' <"$token_file")" >"$work/service-token"
    args+=(-H @"$work/service-token")
  fi
  if [ -n "$body" ]; then
    printf '%s' "$body" >"$work/request-body"
    args+=(-H "Content-Type: $type" --data-binary @"$work/request-body")
  fi
  if [ -n "$bearer" ]; then
    printf 'Authorization: Bearer %s\n' "$bearer" >"$work/bearer"
    args+=(-H @"$work/bearer")
  fi
  [ -z "$forged_member" ] || args+=(-H "X-JayPay-Member-Id: $forged_member")
  printf 'url = "%s"\n' "$url" >"$work/request-url"
  : >"$work/body"
  case "$url" in
    http://localhost[:/]* | http://127.0.0.1[:/]*)
      http_status=$(curl "${args[@]}" --config "$work/request-url" 2>"$work/curl-error") || true ;;
    *)
      {
        [ -z "$claimed" ] || printf 'header = "X-JayPay-Service: %s"\n' "$claimed"
        printf 'request = "%s"\n' "$method"
        printf 'header = "traceparent: 00-%s-%s-01"\n' "$trace" "$(hex 8)"
        [ -z "$body" ] || printf 'header = "Content-Type: %s"\ndata-binary = "%s"\n' "$type" "$(config_string "$body")"
        [ -z "$bearer" ] || printf 'header = "Authorization: Bearer %s"\n' "$bearer"
        [ -z "$forged_member" ] || printf 'header = "X-JayPay-Member-Id: %s"\n' "$forged_member"
      } >"$work/container-config"
      python3 "$root/scripts/stack/compose_probe.py" ${probe[@]+"${probe[@]}"} "$url" \
        <"$work/container-config" >"$work/container-out" 2>"$work/curl-error" || true
      http_status=$(tail -n 1 "$work/container-out")
      sed '$d' "$work/container-out" >"$work/body" ;;
  esac
}

config_string() {
  local value=${1//\\/\\\\}
  printf '%s' "${value//\"/\\\"}"
}

request() {
  local what=$1
  shift
  call "$@"
  [ "$http_status" = 200 ] || fail "$what returned HTTP $http_status: $(response)"
}

expect() {
  local what=$1 expected=$2
  shift 2
  call "$@"
  [ "$http_status" = "$expected" ] || fail "$what returned HTTP $http_status instead of $expected: $(response)"
}

refused() {
  local what=$1 expected=$2 error=$3
  shift 3
  call "$@"
  [ "$http_status" = "$expected" ] && grep -q "\"error\":\"$error\"" "$work/body" ||
    fail "$what returned HTTP $http_status instead of $expected $error: $(response)"
}

as() {
  bearer=$1
  shift
  "$@"
  bearer=""
}

json_field() {
  python3 - "$work/body" "$1" <<'PY' 2>/dev/null || true
import json, sys
value = json.load(open(sys.argv[1]))
for part in sys.argv[2].split("."):
    value = value[int(part)] if isinstance(value, list) else value.get(part)
print("" if value is None else value)
PY
}

json_has() {
  python3 - "$work/body" "$1" <<'PY' 2>/dev/null
import json, sys
sys.exit(0 if sys.argv[2] in json.load(open(sys.argv[1])) else 1)
PY
}

eventually() {
  local seconds=$1 what=$2
  shift 2
  local deadline=$(($(date +%s) + seconds))
  until "$@"; do
    [ "$(date +%s)" -lt "$deadline" ] || fail "$what after ${seconds}s ($(cat "$work/last"))"
    sleep 2
  done
}

clickhouse_query() {
  curl -sS --fail-with-body --max-time 30 -H @"$work/clickhouse-auth" --data-binary "$1" \
    "$clickhouse/?database=otel&default_format=TSV" 2>&1 || true
}

wallet_balance_is() {
  local member=$1 expected=$2 balance=""
  call POST "$money/money/member-money" "$(hex 16)" "{\"targetMembershipIds\":[\"$member\"]}"
  [ "$http_status" != 200 ] || balance=$(json_field 0.balance)
  observed "HTTP $http_status, balance ${balance:-none}: $(response)"
  [ "$balance" = "$expected" ]
}

has_no_wallet() {
  call POST "$money/money/member-money" "$(hex 16)" "{\"targetMembershipIds\":[\"$1\"]}"
  observed "HTTP $http_status: $(response)"
  [ "$http_status" = 200 ] && [ "$(tr -d '[:space:]' <"$work/body")" = "[]" ]
}

wallets_total_is() {
  local expected=$1 total=""
  shift
  call POST "$money/money/member-money" "$(hex 16)" \
    "$(python3 -c 'import json, sys; print(json.dumps({"targetMembershipIds": sys.argv[1:]}))' "$@")"
  [ "$http_status" != 200 ] || total=$(python3 -c 'import json, sys; print(sum(w["balance"] for w in json.load(open(sys.argv[1]))))' "$work/body" 2>/dev/null)
  observed "HTTP $http_status, total ${total:-none} of $*: $(response)"
  [ "$total" = "$expected" ]
}

bank_account_registered() {
  local aggregate=""
  call GET "$banking/banking/account/$1" "$(hex 16)"
  [ "$http_status" != 200 ] || aggregate=$(json_field aggregateIdentifier)
  observed "HTTP $http_status, aggregate ${aggregate:-none}: $(response)"
  [ -n "$aggregate" ]
}

payment_settled() {
  call GET "$admin/api/payment/payment/normal-status?size=200" "$(hex 16)"
  observed "HTTP $http_status: $(response)"
  [ "$http_status" = 200 ] && python3 -c 'import json, sys; page = json.load(open(sys.argv[1])); sys.exit(0 if all(p["paymentId"] != int(sys.argv[2]) for p in page["payments"]) and page["nextAfter"] is None else 1)' "$work/body" "$1"
}

region_total_is() {
  local expected=$1 total=""
  call GET "$admin/api/money-query/money/query/get-money-sum-by-address/$region" "$(hex 16)"
  [ "$http_status" != 200 ] || total=$(cat "$work/body")
  observed "HTTP $http_status, total ${total:-none}: $(response)"
  [ "$total" = "$expected" ]
}

flow_is() {
  local type=$1 flow=$2 status=$3 failed=$4 steps=$5
  call GET "$admin/api/event-flow/flows/$type/$flow" "$(hex 16)"
  observed "HTTP $http_status: $(response)"
  [ "$http_status" = 200 ] && python3 - "$work/body" "$status" "$failed" "$steps" <<'PY'
import json, sys
flow = json.load(open(sys.argv[1]))
steps = [step["step"] for step in flow["steps"]]
failed = [step["step"] for step in flow["steps"] if step["outcome"] == "FAILED"]
sys.exit(0 if flow["status"] == sys.argv[2] and (flow["failedStep"] or "") == sys.argv[3]
         and steps == sys.argv[4].split() and failed[:1] == sys.argv[3].split() else 1)
PY
}

cluster() { kubectl --context "${SMOKE_CONTEXT:?scripts/cluster/k8s.sh sets it}" --namespace "${SMOKE_NAMESPACE:?scripts/cluster/k8s.sh sets it}" "$@"; }

every_namespace() {
  local each
  for each in ${SMOKE_NAMESPACES:-$SMOKE_NAMESPACE}; do
    kubectl --context "${SMOKE_CONTEXT:?scripts/cluster/k8s.sh sets it}" --namespace "$each" "$@" || return 1
  done
}

sites=("web $web" "admin $admin" "partner $partner" "settlement $settlement" "developers $developers")
[ -z "$shop" ] || sites+=("shop $shop")

replace_site_containers() {
  local site app url old scale=() services=()
  for site in "${sites[@]}"; do
    read -r app url <<<"$site"
    services+=("frontend-$app")
    scale+=(--scale "frontend-$app=2")
  done
  old=$("${compose[@]}" ps -q "${services[@]}") || fail "could not list the site containers"
  "${compose[@]}" up --detach --wait --no-recreate "${scale[@]}" "${services[@]}" >"$work/replace" 2>&1 &&
    docker stop $old >>"$work/replace" 2>&1 &&
    docker rm $old >>"$work/replace" 2>&1 ||
    fail "could not replace the site containers: $(tail -5 "$work/replace")"
}

page_title() { sed -n 's:.*<title>\(.*\)</title>.*:\1:p' "$1"; }

sites_serve_their_own_pages() {
  local site app url expected title
  for site in "${sites[@]}"; do
    read -r app url <<<"$site"
    expected=$(page_title "$root/frontend/apps/$app/index.html")
    : >"$work/body"
    http_status=$(curl -sS -o "$work/body" -w '%{http_code}' --max-time 3 "$url/" 2>"$work/curl-error") || true
    title=$(page_title "$work/body")
    observed "$url/ answered HTTP $http_status with the page '$title' instead of '$expected'"
    [ "$http_status" = 200 ] && [ -n "$expected" ] && [ "$title" = "$expected" ] || return 1
  done
}

site_response() {
  : >"$work/body"
  : >"$work/headers"
  http_status=$(curl -sS -D "$work/headers" -o "$work/body" -w '%{http_code}' --max-time 10 "$1" 2>"$work/curl-error") || true
}

header_value() { grep -i "^$1:" "$work/headers" | tail -1 | sed 's/^[^:]*: *//' | tr -d '\r'; }

site_headers_hold() {
  local app=$1 url=$2 policy asset
  site_response "$url/"
  [ "$http_status" = 200 ] || fail "$url/ returned HTTP $http_status: $(response)"
  [ "$(header_value Cache-Control)" = no-cache ] || fail "$url/ answered Cache-Control '$(header_value Cache-Control)' instead of no-cache"
  [ "$(header_value X-Content-Type-Options)" = nosniff ] || fail "$url/ answered X-Content-Type-Options '$(header_value X-Content-Type-Options)'"
  [ "$(header_value Referrer-Policy)" = no-referrer ] || fail "$url/ answered Referrer-Policy '$(header_value Referrer-Policy)'"
  policy=$(header_value Content-Security-Policy)
  case "$policy" in
    *"default-src 'self';"*"frame-ancestors 'none'"*) ;;
    *) fail "$url/ answered the Content-Security-Policy '$policy'" ;;
  esac
  if [ "$app" = partner ]; then
    case "$policy" in
      *"connect-src 'self' $web;"*) ;;
      *) fail "the Content-Security-Policy of $url/ does not let the partner site fetch its tokens from $web: '$policy'" ;;
    esac
  fi
  asset=$(grep -o '/assets/[^"]*\.js' "$work/body" | head -1)
  [ -n "$asset" ] || fail "$url/ names no script under /assets/"
  site_response "$url$asset"
  [ "$http_status" = 200 ] || fail "$url$asset returned HTTP $http_status"
  case "$(header_value Cache-Control)" in
    *immutable*) ;;
    *) fail "$url$asset answered Cache-Control '$(header_value Cache-Control)', so a browser asks for it again" ;;
  esac
  site_response "$url/assets/gone-$(hex 8).js"
  [ "$http_status" = 404 ] || fail "an asset that $url does not have returned HTTP $http_status instead of 404: $(response)"
}

postgres_number() {
  if [ "$stack" = kubernetes ]; then
    cluster exec postgres-0 -- psql -U jaypay -d "$1" -tAc "$2"
  else
    docker exec "$("${compose[@]}" ps -q postgres)" psql -U jaypay -d "$1" -tAc "$2"
  fi
}

sign_in_to_postgres() {
  if [ "$stack" = kubernetes ]; then
    cluster exec postgres-0 -- psql -U "$1" -d "$2" -tAc "SELECT 1" 2>&1
  else
    docker exec "$("${compose[@]}" ps -q postgres)" psql -U "$1" -d "$2" -tAc "SELECT 1" 2>&1
  fi
}

wallet_reaches_only_its_database() {
  [ "$(sign_in_to_postgres wallet wallet)" = 1 ] || fail "the user wallet cannot sign in to the database wallet: $(sign_in_to_postgres wallet wallet)"
  for database in $(sed -n 's/^CREATE DATABASE \([a-z_]*\);$/\1/p' "$root/infra/docker/postgres/initdb.d/01-databases.sql"); do
    [ "$database" = wallet ] && continue
    case "$(sign_in_to_postgres wallet "$database")" in
      *"permission denied for database"*) ;;
      *) fail "the user wallet signed in to the database $database, which belongs to another service" ;;
    esac
  done
}

copies_are_current() {
  call GET "$settlement/api/payment/settlement/reports/copies" "$(hex 16)"
  observed "HTTP $http_status $(response)"
  [ "$http_status" = 200 ] && python3 - "$work/body" <<'PY'
import json, sys
copies = json.load(open(sys.argv[1]))["copies"]
sys.exit(0 if len(copies) == 5 and all(copy["state"] == "CURRENT" for copy in copies) else 1)
PY
}

report_sum() {
  python3 - "$work/body" "$1" <<'PY'
import json, sys
print(sum(row[sys.argv[2]] for row in json.load(open(sys.argv[1]))["rows"]))
PY
}

reports_match_postgres() {
  local days="(requested_at AT TIME ZONE 'UTC')::date > (now() AT TIME ZONE 'UTC')::date - 30" sales failed payables in_postgres
  as "$reports_viewer" call GET "$settlement/api/payment/settlement/reports/sales?merchantId=$merchant" "$(hex 16)"
  [ "$http_status" = 200 ] || { observed "the sales report returned HTTP $http_status $(response)"; return 1; }
  sales=$(report_sum sales)
  as "$reports_viewer" call GET "$settlement/api/payment/settlement/reports/failed-payments?merchantId=$merchant" "$(hex 16)"
  [ "$http_status" = 200 ] || { observed "the failed payments report returned HTTP $http_status $(response)"; return 1; }
  failed=$(report_sum failed)
  as "$reports_viewer" call GET "$settlement/api/payment/settlement/reports/payables?merchantId=$merchant" "$(hex 16)"
  [ "$http_status" = 200 ] || { observed "the payables report returned HTTP $http_status $(response)"; return 1; }
  payables=$(json_field rows.0.balance)
  in_postgres="$(postgres_number payment "SELECT coalesce(sum(request_price), 0) FROM payment WHERE franchise_id = $merchant AND payment_status IN ('PAID', 'SETTLED') AND $days") $(postgres_number payment "SELECT count(*) FROM payment WHERE franchise_id = $merchant AND payment_status = 'FAILED' AND $days") $(postgres_number money "SELECT coalesce(-sum(amount), 0) FROM ledger_line WHERE account_type = 'MERCHANT_PAYABLES' AND account_owner = '$merchant'")"
  observed "the reports of merchant $merchant say sales $sales, failed $failed, payables ${payables:-none} and PostgreSQL says $in_postgres"
  [ "$sales" -gt 0 ] && [ "$sales $failed $payables" = "$in_postgres" ]
}

postgres_memory_percent() {
  local cgroup='cat /sys/fs/cgroup/memory.current /sys/fs/cgroup/memory.max && sed -n "s/^active_file //p; s/^inactive_file //p" /sys/fs/cgroup/memory.stat'
  if [ "$stack" = kubernetes ]; then
    cluster exec postgres-0 -- sh -c "$cgroup"
  else
    docker exec "$("${compose[@]}" ps -q postgres)" sh -c "$cgroup"
  fi | awk '{ v[NR] = $1 } END { if (NR != 4 || v[2] !~ /^[0-9]+$/) exit 1; printf "%d %d\n", (v[1] - v[3] - v[4]) * 100 / v[2], (v[3] + v[4]) * 100 / v[2] }'
}

started_at() {
  local container
  if [ "$stack" = kubernetes ]; then
    cluster get pods --selector "app.kubernetes.io/name=$1" \
      --output jsonpath='{.items[0].status.containerStatuses[0].state.running.startedAt}' 2>/dev/null
  else
    container=$("${compose[@]}" ps -q "$1")
    [ -z "$container" ] || docker inspect -f '{{.State.StartedAt}}' "$container"
  fi
}

service_logged_since_start() {
  local service=$1 started count
  started=$(started_at "$service")
  [ -n "$started" ] || { observed "$service is not running"; return 1; }
  count=$(clickhouse_query "SELECT count() FROM otel_logs WHERE ServiceName = '$service' AND Timestamp >= parseDateTime64BestEffort('$started', 9)")
  observed "$service has ${count:-no} log lines since it started at $started"
  [ "${count:-0}" -gt 0 ] 2>/dev/null
}

component_logged() {
  local count
  count=$(clickhouse_query "SELECT count() FROM otel_logs WHERE ServiceName = '$1' AND ResourceAttributes['jaypay.logs'] = 'component'")
  observed "$1 has ${count:-no} log lines"
  [ "${count:-0}" -gt 0 ] 2>/dev/null
}

trace_spans() {
  local trace=$1 required=$2 found missing=""
  found=$(clickhouse_query "SELECT arrayStringConcat(arraySort(groupUniqArray(ServiceName)), ',') FROM otel_traces WHERE TraceId = '$trace'")
  for service in ${required//,/ }; do
    case ",$found," in
      *",$service,"*) ;;
      *) missing="$missing $service" ;;
    esac
  done
  observed "trace $trace spans [${found}], missing [${missing# }]"
  [ -z "$missing" ]
}

as_grafana_reader() {
  curl -sS -o "$work/body" -w '%{http_code}' --max-time 30 -H @"$work/clickhouse-grafana-auth" --data-binary "$1" \
    "$clickhouse/?database=otel&default_format=TSV" 2>"$work/curl-error" || true
}

as_membership_vault() {
  local method=$1 path=$2 body=${3:-}
  local args=(-sS -o "$work/body" -w '%{http_code}' --max-time 30 -X "$method" -H @"$work/vault-membership-auth")
  [ -z "$body" ] || args+=(-H "Content-Type: application/json" --data-binary "$body")
  curl "${args[@]}" "$vault/v1/$path" 2>"$work/curl-error" || true
}

root_containers() {
  if [ "$stack" = kubernetes ]; then
    every_namespace get pods --output json | python3 -c '
import json, sys
text, decoder, pods = sys.stdin.read().strip(), json.JSONDecoder(), []
while text:
    document, end = decoder.raw_decode(text)
    pods += document["items"]
    text = text[end:].strip()
for pod in pods:
    spec = pod["spec"]
    for container in spec.get("initContainers", []) + spec["containers"]:
        context = {**(spec.get("securityContext") or {}), **(container.get("securityContext") or {})}
        if context.get("runAsNonRoot") is not True or not context.get("runAsUser"):
            print(pod["metadata"]["name"] + "/" + container["name"])
'
  else
    "${compose[@]}" ps --quiet |
      xargs docker inspect --format '{{.Name}}|{{.Config.User}}|{{.HostConfig.ReadonlyRootfs}}|{{json .HostConfig.CapDrop}}|{{range .Mounts}}{{.Destination}}:{{.RW}},{{end}}' |
      awk -F'|' '{ split($2, id, ":"); logs = "/var/lib/docker/containers:false,"; place = "/var/lib/otelcol:true,"
        if ((id[1] == "" || id[1] == "0" || id[1] == "root") && !($3 "|" $4 == "true|[\"ALL\"]" && ($5 == logs place || $5 == place logs))) print substr($1, 2) }'
  fi
}

wide_ports() {
  if [ "$stack" = kubernetes ]; then
    every_namespace get services --output jsonpath='{range .items[?(@.spec.type!="ClusterIP")]}{.metadata.name} {.spec.type}{"\n"}{end}'
  else
    "${compose[@]}" ps --format '{{.Name}} {{.Ports}}' | tr ',' '\n' |
      awk '/->/ && !/127\.0\.0\.1:[0-9-]+->/'
  fi
}

trace_has_logs() {
  local count
  count=$(clickhouse_query "SELECT count() FROM otel_logs WHERE TraceId = '$1'")
  observed "trace $1 has ${count:-no} log lines"
  [ "${count:-0}" -gt 0 ] 2>/dev/null
}

listed_traces() {
  python3 - "$root/infra/docker/grafana/dashboards/traces.json" "${SMOKE_NAMESPACE:-.*}" <<'PY'
import json, re, sys
dashboard = json.load(open(sys.argv[1]))
query = next(v["query"]["rawSql"] for v in dashboard["templating"]["list"] if v["name"] == "trace_id")
print(re.sub(r" LIMIT \d+$", "", query.replace("$__timeFilter(Timestamp)", "Timestamp >= now() - INTERVAL 1 HOUR").replace("$env", sys.argv[2])))
PY
}

trace_listed() {
  local count
  count=$(clickhouse_query "SELECT count() FROM ($(listed_traces)) WHERE TraceId = '$1'")
  observed "the traces dashboard lists trace $1 ${count:-no} times"
  [ "$count" = 1 ]
}

targets_up() {
  curl -sS --max-time 10 "$prometheus/api/v1/targets?state=active" >"$work/targets" 2>"$work/curl-error" || { observed "Prometheus: $(cat "$work/curl-error")"; return 1; }
  local report
  if report=$(python3 "$root/scripts/stack/scrape_targets.py" "$work/targets" "$management_port" "${SMOKE_NAMESPACE:-}" "${services[@]}" "${jobs[@]}"); then
    observed "$report"
    return 0
  fi
  observed "$report"
  return 1
}

gateway_scraped() {
  curl -sS --max-time 10 "$prometheus/api/v1/targets?state=active" >"$work/targets" 2>"$work/curl-error" || { observed "Prometheus: $(cat "$work/curl-error")"; return 1; }
  local report
  if report=$(python3 - "$work/targets" <<'PY'
import json, sys
targets = [t for t in json.load(open(sys.argv[1]))["data"]["activeTargets"] if t["labels"].get("job") == "gateway"]
down = sorted(f"{t['scrapeUrl']} ({t['lastError'] or t['health']})" for t in targets if t["health"] != "up")
print(f"{len(targets) - len(down)} of {len(targets)} proxies of the gateway scraped" + (f", down: {', '.join(down)}" if down else ""))
sys.exit(0 if targets and not down else 1)
PY
  ); then
    observed "$report"
    return 0
  fi
  observed "$report"
  return 1
}

grafana_lists_rule() {
  python3 - "$work/body" "$1" <<'PY'
import json, sys
groups = json.load(open(sys.argv[1]))["data"]["groups"]
sys.exit(0 if any(rule["name"] == sys.argv[2] for group in groups for rule in group["rules"]) else 1)
PY
}

gateway_stats() {
  local pods pod
  pods=$(kubectl --context "${SMOKE_CONTEXT:?scripts/cluster/k8s.sh sets it}" --namespace envoy-gateway-system get pods --field-selector status.phase=Running \
    --selector "gateway.envoyproxy.io/owning-gateway-namespace=$SMOKE_NAMESPACE,gateway.envoyproxy.io/owning-gateway-name=gateway" --output name) || return 1
  for pod in $pods; do
    kubectl --context "${SMOKE_CONTEXT:?scripts/cluster/k8s.sh sets it}" get --raw "/api/v1/namespaces/envoy-gateway-system/pods/${pod#pod/}:19001/proxy/stats/prometheus" || return 1
  done
}

sign_ups_failed_open() {
  local count
  if count=$(gateway_stats 2>"$work/gateway-stats-error" | python3 "$root/scripts/stack/rate_limit.py" failed-open "httproute/$SMOKE_NAMESPACE/web-open-membership/" 2>>"$work/gateway-stats-error"); then
    echo "$count"
  else
    log "could not read how many sign-ups failed calls to the rate limit service let through: $(tr -s '\n' ' ' <"$work/gateway-stats-error")" >&2
  fi
}

case "$stack" in
  compose | kubernetes) ;;
  *) fail "SMOKE_STACK is $stack, use compose or kubernetes" ;;
esac
[ -f "$env_file" ] || fail "$env_file is missing, run scripts/stack/init-env.py first"
clickhouse_password=$(sed -n 's/^CLICKHOUSE_PASSWORD=//p' "$env_file")
umask 077
printf 'X-ClickHouse-User: otel\nX-ClickHouse-Key: %s\n' "$clickhouse_password" >"$work/clickhouse-auth"
printf 'X-ClickHouse-User: grafana\nX-ClickHouse-Key: %s\n' "$(sed -n 's/^CLICKHOUSE_GRAFANA_PASSWORD=//p' "$env_file")" >"$work/clickhouse-grafana-auth"
printf 'X-Vault-Token: %s\n' "$(sed -n 's/^VAULT_MEMBERSHIP_TOKEN=//p' "$env_file")" >"$work/vault-membership-auth"
run=$(date +%s)
region="Smoke-$run"

if [ "$stack" = compose ]; then
  log "every service and job of the Compose stack checks the proof of its callers"
  (cd "$root" && python3 scripts/stack/compose_probe.py --check) ||
    fail "the Compose stack does not run the proven identities of this checkout, run make up"
  log "a service refuses a call without a token, a name without its proof and the token of the gateway under another name"
  probe=(--unproven)
  refused "a call to money-service without a token" 401 SERVICE_TOKEN_MISSING GET "$money/ledger/reconciliation" "$(hex 16)"
  for claimed in gateway payment-service; do
    refused "a call to banking-service that only names $claimed" 401 SERVICE_TOKEN_MISSING \
      POST "$banking/banking/firmbanking/request" "$(hex 16)" '{"requestId":"smoke-unproven"}'
  done
  claimed=""
  probe=(--named payment-service)
  refused "the token of the gateway under the name payment-service" 403 SERVICE_NAME_MISMATCH GET "$money/ledger/reconciliation" "$(hex 16)"
  probe=()
fi

log "the customer site, the admin console and the settlement site answer"
for site in "$web" "$admin" "$settlement"; do
  request "GET $site/" GET "$site/" "$(hex 16)"
done

customer_password=$(generated)

staff_setting() { sed -n "s/^STAFF_$1=//p" "$env_file"; }

sign_in_staff() {
  python3 "$root/scripts/stack/sign_in.py" "$admin" staff jaypay-admin-console "$1" <<<"$2" >"$work/staff-tokens" 2>"$work/staff-refusal"
}

staff_sign_in_refused() {
  local status=0
  sign_in_staff "$1" "$2" || status=$?
  [ "$status" = 3 ] || fail "$3, the sign in exited $status: $(cat "$work/staff-refusal")"
}

staff_token() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$work/staff-tokens" "$1"; }

token_claim() {
  python3 -c '
import base64, json, sys
payload = sys.stdin.read().split(".")[1]
value = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
for part in sys.argv[1].split("."):
    value = value.get(part)
print(" ".join(value) if isinstance(value, list) else value)
' "$2" <<<"$1"
}

sign_in_default_staff() {
  sign_in_staff "$(staff_setting "$1_USERNAME")" "$(staff_setting "$1_PASSWORD")" ||
    fail "sign in of the default $1 account was refused: $(cat "$work/staff-refusal")"
  signed_in=$(staff_token access_token)
  [ "$(token_claim "$signed_in" realm_access.roles)" = "$(tr '[:upper:]' '[:lower:]' <<<"$1")" ] ||
    fail "the default $1 account carries the realm roles $(token_claim "$signed_in" realm_access.roles)"
  [ "$(token_claim "$signed_in" iss)" = "$admin/realms/staff" ] ||
    fail "the token of the default $1 account was issued by $(token_claim "$signed_in" iss)"
}

as_staff() {
  local role=$1
  shift
  sign_in_default_staff "$role"
  as "$signed_in" "$@"
}

sign_in_settlement() {
  python3 "$root/scripts/stack/sign_in.py" "$settlement" staff jaypay-settlement-site "$(staff_setting "$1_USERNAME")" <<<"$(staff_setting "$1_PASSWORD")" \
    >"$work/settlement-tokens" 2>"$work/settlement-refusal" ||
    fail "sign in of the default $1 account to the settlement site was refused: $(cat "$work/settlement-refusal")"
  signed_in=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["access_token"])' "$work/settlement-tokens")
  [ "$(token_claim "$signed_in" azp)" = jaypay-settlement-site ] ||
    fail "the settlement site sign in of the default $1 account gave a token of $(token_claim "$signed_in" azp)"
  [ "$(token_claim "$signed_in" iss)" = "$admin/realms/staff" ] ||
    fail "the settlement site token of the default $1 account was issued by $(token_claim "$signed_in" iss)"
}

as_settlement() {
  local role=$1
  shift
  sign_in_settlement "$role"
  as "$signed_in" "$@"
}

sign_up() {
  local name=$1 email=$2 corp=${3:-false}
  smoke_customers+=("$email")
  local sign_up_body='{"name":"'"$name"'","email":"'"$email"'","password":"'"$customer_password"'","address":"'"$region"'","corp":false}'
  call POST "$web/api/membership/memberships" "$(hex 16)" "$sign_up_body"
  if [ "$http_status" = 429 ] && [ "$stack" = kubernetes ]; then
    log "sign-up is limited for the rest of this minute, by an earlier run, waiting for the next"
    sleep "$(python3 "$root/scripts/stack/rate_limit.py" wait 61)"
    call POST "$web/api/membership/memberships" "$(hex 16)" "$sign_up_body"
  fi
  [ "$http_status" = 200 ] || fail "sign up of $name returned HTTP $http_status: $(response)"
  signed_up=$(json_field membershipId)
  [ -n "$signed_up" ] || fail "sign up of $name answered without a membershipId: $(response)"
  ! json_has refreshToken || fail "sign up of $name answered with a refresh token: $(response)"
  ! grep -q -F "$customer_password" "$work/body" || fail "sign up of $name answered with the password"
  printf '%s' "$email" >"$work/member-$signed_up.email"
  [ "$corp" = true ] || return 0
  local member_url="$admin/api/membership/memberships/$signed_up" corporate
  as_staff OPERATOR request "the staff lookup of $name" GET "$member_url" "$(hex 16)"
  corporate=$(python3 -c 'import json, sys; member = json.load(open(sys.argv[1])); member.update(corp=True, reasonCode="CUSTOMER_REQUEST", reason="The smoke test makes a shop corporate"); print(json.dumps(member))' "$work/body")
  as_staff OPERATOR request "making $name corporate" PUT "$member_url" "$(hex 16)" "$corporate"
  [ "$(json_field corp)" = True ] || fail "making $name corporate answered $(response)"
}

admission_of() {
  python3 -c 'import json, sys; sys.path.insert(0, sys.argv[1]); import business_number; print(json.dumps({"businessNumber": business_number.of_member(sys.argv[2]), "representativeName": "Smoke Representative", "termsAccepted": True}))' "$root/scripts/stack" "$1"
}

apply_as_merchant() {
  as_member "$1" request "the admission of member $1 as a merchant" PUT "$web/api/payment/merchants/$1/admission" "$(hex 16)" "$(admission_of "$1")"
  [ "$(json_field merchantId)/$(json_field merchantStatus)" = "$1/ACTIVE" ] || fail "the admission of member $1 as a merchant answered $(response)"
}

sign_in_customer() {
  python3 "$root/scripts/stack/sign_in.py" "$web" customer jaypay-customer-site "$1" <<<"$2" >"$work/customer-tokens" 2>"$work/customer-refusal"
}

member_tokens() {
  local id=$1 signed_at
  signed_at=$(cat "$work/member-$id.at" 2>/dev/null || echo 0)
  if [ $(($(date +%s) - signed_at)) -ge 60 ]; then
    sign_in_customer "$(cat "$work/member-$id.email")" "$customer_password" ||
      fail "sign in of member $id was refused: $(cat "$work/customer-refusal")"
    mv "$work/customer-tokens" "$work/member-$id.tokens"
    date +%s >"$work/member-$id.at"
  fi
}

member_token() {
  python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$work/member-$1.tokens" "${2:-access_token}"
}

as_member() {
  local id=$1
  shift
  member_tokens "$id"
  as "$(member_token "$id")" "$@"
}

open_wallet() {
  request "wallet creation for member $1" POST "$money/money/create-member-money" "$(hex 16)" '{"membershipId":"'"$1"'"}'
  eventually 60 "the wallet of member $1 never appeared" wallet_balance_is "$1" 0
}

log "sign up through the web site"
sign_up "Smoke Tester" "smoke-$run@example.com"
membership_id=$signed_up
log "member $membership_id"

log "register a bank account"
account='{"membershipId":"'$membership_id'","bankName":"Shinhan Bank","bankAccountNumber":"1002-'$run'","valid":true}'
request "bank account registration" POST "$banking/banking/account/register" "$(hex 16)" "$account"
eventually 60 "the bank account never got an aggregate" bank_account_registered "$membership_id"

log "open a wallet"
open_wallet "$membership_id"

log "wallet-service signs in to PostgreSQL as a user that reaches only its own database"
wallet_reaches_only_its_database

log "top up 10000 through the saga"
saga_trace=$(hex 16)
saga_top_up='{"requestId":"smoke-saga-'$run'","targetMembershipId":"'$membership_id'","amount":10000}'
request "saga top-up" POST "$wallet/money/increase-eda" "$saga_trace" "$saga_top_up"
eventually 90 "the saga top-up never reached the wallet" wallet_balance_is "$membership_id" 10000
request "repeated saga top-up" POST "$wallet/money/increase-eda" "$(hex 16)" "$saga_top_up"

log "top up 5000 more through the saga"
kafka_trace=$(hex 16)
request "second saga top-up" POST "$wallet/money/increase-eda" "$kafka_trace" '{"requestId":"smoke-saga-2-'$run'","targetMembershipId":"'$membership_id'","amount":5000}'
eventually 90 "the second saga top-up never reached the wallet" wallet_balance_is "$membership_id" 15000

log "top up 2000 through the customer site, the way the wallet page does"
site_top_up='{"requestId":"smoke-site-'$run'","targetMembershipId":"'$membership_id'","amount":2000}'
as_member "$membership_id" request "top-up through the customer site" POST "$web/api/money/money/increase-eda" "$(hex 16)" "$site_top_up"
[ "$(json_field moneyChangingResultStatus)" = 0 ] || fail "the top-up through the customer site returned $(response)"
eventually 90 "the top-up through the customer site never reached the wallet" wallet_balance_is "$membership_id" 17000

log "a repeated top-up answers with its result and changes nothing"
as_member "$membership_id" request "repeated top-up through the customer site" POST "$web/api/money/money/increase-eda" "$(hex 16)" "$site_top_up"
[ "$(json_field moneyChangingResultStatus)" = 1 ] || fail "the repeated top-up answered $(response)"
as_member "$membership_id" expect "a reused request id for another amount" 409 POST "$web/api/money/money/increase-eda" "$(hex 16)" \
  '{"requestId":"smoke-site-'$run'","targetMembershipId":"'$membership_id'","amount":3000}'
wallet_balance_is "$membership_id" 17000 || fail "a repeated top-up changed the wallet: $(cat "$work/last")"

log "money-service refuses amounts that are not positive or above the limit, and a decrease beyond the balance"
for amount in -1000 0 10000001 1.5; do
  as_member "$membership_id" expect "a top-up of $amount" 400 POST "$web/api/money/money/increase-eda" "$(hex 16)" \
    '{"requestId":"smoke-bad-'$(hex 8)'","targetMembershipId":"'$membership_id'","amount":'$amount'}'
  [ "$(json_field error)" = INVALID_AMOUNT ] || fail "a top-up of $amount answered $(response)"
done
request "decrease beyond the balance" POST "$money/money/decrease" "$(hex 16)" \
  '{"requestId":"smoke-overdraw-'$run'","targetMembershipId":"'$membership_id'","amount":17001}'
[ "$(json_field moneyChangingResultStatus)" = 2 ] || fail "a decrease beyond the balance answered $(response)"
wallet_balance_is "$membership_id" 17000 || fail "a refused change moved the wallet: $(cat "$work/last")"

log "send 5000 to another member"
sign_up "Smoke Receiver" "smoke-receiver-$run@example.com"
receiver=$signed_up
open_wallet "$receiver"
wallets_total_is 17000 "$membership_id" "$receiver" || fail "the two wallets did not hold 17000 before the remittance: $(cat "$work/last")"
remit() {
  as_member "$2" call POST "$web/api/remittance/remittance/request" "$(hex 16)" \
    '{"requestId":"'"$1"'","fromMembershipId":"'"$2"'","toMembershipId":"'"$3"'","remittanceType":0,"amount":'"$4"'}'
}
remit "smoke-newcomer-in-$run" "$membership_id" "$receiver" 1000
[ "$http_status" = 400 ] && [ "$(json_field error)" = INVALID_RECEIVER ] || fail "a remittance to a member without a bank account answered HTTP $http_status: $(response)"
remit "smoke-newcomer-out-$run" "$receiver" "$membership_id" 1000
[ "$http_status" = 400 ] && [ "$(json_field error)" = INVALID_SENDER ] || fail "a remittance from a member without a bank account answered HTTP $http_status: $(response)"
wallets_total_is 17000 "$membership_id" "$receiver" || fail "a refused remittance changed the total: $(cat "$work/last")"
as_member "$receiver" request "bank account registration of the receiver" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$receiver'","bankName":"Shinhan Bank","bankAccountNumber":"6002-'$run'"}'
remit "smoke-remit-$run" "$membership_id" "$receiver" 5000
[ "$http_status" = 200 ] || fail "remittance returned HTTP $http_status: $(response)"
[ "$(json_field remittanceStatus)" = COMPLETED ] || fail "remittance returned $(response)"
first_remittance=$(cat "$work/body")
wallet_balance_is "$membership_id" 12000 || fail "the remittance did not leave the sender's wallet: $(cat "$work/last")"
wallet_balance_is "$receiver" 5000 || fail "the remittance did not reach the receiver's wallet: $(cat "$work/last")"

log "a repeated remittance answers with the first result and moves nothing more"
remit "smoke-remit-$run" "$membership_id" "$receiver" 5000
[ "$(cat "$work/body")" = "$first_remittance" ] || fail "the repeated remittance answered HTTP $http_status $(response) instead of $first_remittance"
remit "smoke-remit-$run" "$membership_id" "$receiver" 5001
[ "$http_status" = 409 ] && [ "$(json_field error)" = REQUEST_ID_REUSED ] || fail "a reused remittance request id answered HTTP $http_status: $(response)"
wallets_total_is 17000 "$membership_id" "$receiver" || fail "a repeated remittance changed the total: $(cat "$work/last")"
wallet_balance_is "$receiver" 5000 || fail "a repeated remittance changed the receiver's wallet: $(cat "$work/last")"

log "a remittance above the balance fails and moves nothing, and bad remittances are refused"
remit "smoke-overdraw-remit-$run" "$membership_id" "$receiver" 12001
[ "$http_status" = 200 ] && [ "$(json_field remittanceStatus)" = FAILED ] || fail "a remittance above the balance answered HTTP $http_status: $(response)"
wallet_balance_is "$membership_id" 12000 || fail "a failed remittance moved the sender's wallet: $(cat "$work/last")"
wallets_total_is 17000 "$membership_id" "$receiver" || fail "a failed remittance changed the total: $(cat "$work/last")"
for amount in -1000 0 10000001 1.5; do
  remit "smoke-bad-$(hex 8)" "$membership_id" "$receiver" "$amount"
  [ "$http_status" = 400 ] && [ "$(json_field error)" = INVALID_AMOUNT ] || fail "a remittance of $amount answered HTTP $http_status: $(response)"
done
remit "smoke-self-$run" "$membership_id" "$membership_id" 1000
[ "$http_status" = 400 ] && [ "$(json_field error)" = INVALID_RECEIVER ] || fail "a remittance to the sender answered HTTP $http_status: $(response)"
wallet_balance_is "$membership_id" 12000 || fail "a refused remittance moved the sender's wallet: $(cat "$work/last")"

log "the receiver sends 1000 to a bank account, and it leaves the receiver's wallet"
remittance_trace=$(hex 16)
as_member "$receiver" request "bank remittance" POST "$web/api/remittance/remittance/request" "$remittance_trace" \
  '{"requestId":"smoke-bank-remit-'$run'","fromMembershipId":"'$receiver'","toBankName":"Shinhan Bank","toBankAccountNumber":"4002-'$run'","remittanceType":1,"amount":1000}'
[ "$(json_field remittanceStatus)" = COMPLETED ] || fail "the bank remittance returned $(response)"
first_bank_remittance=$(cat "$work/body")
wallet_balance_is "$receiver" 4000 || fail "the bank remittance did not leave the receiver's wallet: $(cat "$work/last")"
as_member "$receiver" request "repeated bank remittance" POST "$web/api/remittance/remittance/request" "$(hex 16)" \
  '{"requestId":"smoke-bank-remit-'$run'","fromMembershipId":"'$receiver'","toBankName":"Shinhan Bank","toBankAccountNumber":"4002-'$run'","remittanceType":1,"amount":1000}'
[ "$(cat "$work/body")" = "$first_bank_remittance" ] || fail "the repeated bank remittance answered $(response) instead of $first_bank_remittance"
wallet_balance_is "$receiver" 4000 || fail "a repeated bank remittance moved the receiver's wallet: $(cat "$work/last")"

log "banking-service sends a transfer once per request id and answers a repeat with the first result"
bank_transfer='{"requestId":"smoke-transfer-'$run'","toBankName":"Shinhan Bank","toBankAccountNumber":"4002-'$run'","moneyAmount":700}'
request "bank transfer" POST "$banking/banking/firmbanking/request" "$(hex 16)" "$bank_transfer"
[ "$(json_field transferStatus)" = SUCCEEDED ] || fail "the bank transfer answered $(response)"
company_account=$(json_field fromBankAccountNumber)
[ -n "$company_account" ] || fail "the bank transfer names no company account: $(response)"
first_transfer=$(cat "$work/body")
request "repeated bank transfer" POST "$banking/banking/firmbanking/request" "$(hex 16)" "$bank_transfer"
[ "$(cat "$work/body")" = "$first_transfer" ] || fail "the repeated bank transfer answered $(response) instead of $first_transfer"
expect "a reused transfer request id for another amount" 409 POST "$banking/banking/firmbanking/request" "$(hex 16)" \
  '{"requestId":"smoke-transfer-'$run'","toBankName":"Shinhan Bank","toBankAccountNumber":"4002-'$run'","moneyAmount":701}'
[ "$(json_field error)" = REQUEST_ID_REUSED ] || fail "a reused transfer request id answered $(response)"
request "transfer to an account the bank refuses" POST "$banking/banking/firmbanking/request" "$(hex 16)" \
  '{"requestId":"smoke-refused-transfer-'$run'","toBankName":"Shinhan Bank","toBankAccountNumber":"4002-'$run'-refused","moneyAmount":700}'
[ "$(json_field transferStatus)" = FAILED ] || fail "a refused transfer answered $(response)"

log "register a second member's bank account synchronously, the way the web site does, and top it up through the saga"
sign_up "Smoke Sync" "smoke-sync-$run@example.com"
sync_member=$signed_up
as_member "$sync_member" request "synchronous bank account registration" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$sync_member'","bankName":"Shinhan Bank","bankAccountNumber":"2002-'$run'","valid":true}'
[ -n "$(json_field aggregateIdentifier)" ] || fail "synchronous registration stored no aggregate: $(response)"
open_wallet "$sync_member"
request "saga top-up of the synchronously registered account" POST "$wallet/money/increase-eda" "$(hex 16)" \
  '{"requestId":"smoke-sync-'$run'","targetMembershipId":"'$sync_member'","amount":4000}'
eventually 90 "the saga top-up of the synchronously registered account never reached the wallet" wallet_balance_is "$sync_member" 4000

wallet_top_up_is() {
  call POST "$wallet/wallet/top-ups" "$(hex 16)" "$1"
  observed "HTTP $http_status: $(response)"
  [ "$http_status" = 200 ] && [ "$(json_field status)" = "$2" ]
}

wallet_top_up='{"requestId":"smoke-wallet-'$run'","membershipId":"'$sync_member'","amount":1500,"bankName":"Shinhan Bank","bankAccountNumber":"2002-'$run'"}'
call POST "$wallet/wallet/top-ups" "$(hex 16)" "$wallet_top_up"
log "top the second member up 1500 more through the saga of wallet-service, which credits the wallet once"
[ "$http_status" = 200 ] && [ "$(json_field status)" = PENDING ] || fail "the top-up through wallet-service returned HTTP $http_status: $(response)"
eventually 90 "the top-up through wallet-service never reached the wallet" wallet_balance_is "$sync_member" 5500
eventually 30 "a repeated top-up through wallet-service never answered SUCCEEDED" wallet_top_up_is "$wallet_top_up" SUCCEEDED
wallet_balance_is "$sync_member" 5500 || fail "a repeated top-up through wallet-service changed the wallet: $(cat "$work/last")"
expect "the requestId of a top-up through wallet-service for another amount" 409 POST "$wallet/wallet/top-ups" "$(hex 16)" \
  '{"requestId":"smoke-wallet-'$run'","membershipId":"'$sync_member'","amount":1501,"bankName":"Shinhan Bank","bankAccountNumber":"2002-'$run'"}'
[ "$(json_field error)" = REQUEST_ID_REUSED ] || fail "the reused requestId of wallet-service answered $(response)"

recharge_failed() {
  call POST "$wallet/money/increase-eda" "$(hex 16)" "$1"
  observed "HTTP $http_status: $(response)"
  [ "$http_status" = 200 ] && [ "$(json_field moneyChangingResultStatus)" = 2 ]
}

log "a saga top-up the bank refuses ends as FAILED and leaves the wallet and the region total alone"
sign_up "Smoke Refused" "smoke-refused-$run@example.com"
refused_member=$signed_up
as_member "$refused_member" request "bank account registration the bank will refuse" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$refused_member'","bankName":"Shinhan Bank","bankAccountNumber":"5002-'$run'-refused","valid":true}'
open_wallet "$refused_member"
refused_top_up='{"requestId":"smoke-refused-'$run'","targetMembershipId":"'$refused_member'","amount":3000}'
request "saga top-up the bank refuses" POST "$wallet/money/increase-eda" "$(hex 16)" "$refused_top_up"
eventually 90 "the refused saga top-up never ended as FAILED" recharge_failed "$refused_top_up"
wallet_balance_is "$refused_member" 0 || fail "a refused saga top-up moved the wallet: $(cat "$work/last")"

log "a top-up of a member without a bank account is refused before it starts and opens no wallet"
unknown_member="9$run"
unknown_top_up='{"requestId":"smoke-unknown-'$run'","targetMembershipId":"'$unknown_member'","amount":6000}'
expect "a top-up of a member without a bank account" 409 POST "$wallet/money/increase-eda" "$(hex 16)" "$unknown_top_up"
[ "$(json_field error)" = BANK_ACCOUNT_NOT_REGISTERED ] || fail "a top-up of a member without a bank account answered $(response)"
has_no_wallet "$unknown_member" || fail "a top-up of a member without a bank account left a wallet: $(cat "$work/last")"

log "pay a corporate merchant 3000 from the wallet of 12000, at the server's fee of 3%"
sign_up "Smoke Merchant" "smoke-merchant-$run@example.com" true
merchant=$signed_up
as_member "$merchant" request "merchant bank account registration" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$merchant'","bankName":"Shinhan Bank","bankAccountNumber":"3002-'$run'","valid":true}'
apply_as_merchant "$merchant"
payment_trace=$(hex 16)
payment='{"requestId":"smoke-pay-'$run'","requestMembershipId":"'$membership_id'","franchiseId":"'$merchant'","requestPrice":3000}'
as_member "$membership_id" request "payment" POST "$web/api/payment/payment/request" "$payment_trace" "$payment"
payment_id=$(json_field paymentId)
[ -n "$payment_id" ] || fail "payment returned $(response)"
[ "$(json_field paymentStatus)" = PAID ] || fail "payment was not paid: $(response)"
[ "$(json_field fee)/$(json_field payout)" = 90/2910 ] || fail "payment charged the wrong fee: $(response)"
first_payment=$(cat "$work/body")
eventually 30 "the payment never left the payer's wallet" wallet_balance_is "$membership_id" 9000

log "a repeated payment answers with the first result and takes nothing more"
as_member "$membership_id" request "repeated payment" POST "$web/api/payment/payment/request" "$(hex 16)" "$payment"
repeated_payment=$(cat "$work/body")
[ "${repeated_payment/\"paymentStatus\":\"SETTLED\"/\"paymentStatus\":\"PAID\"}" = "$first_payment" ] ||
  fail "the repeated payment answered $(response) instead of $first_payment"
as_member "$membership_id" expect "a reused payment request id for another price" 409 POST "$web/api/payment/payment/request" "$(hex 16)" \
  '{"requestId":"smoke-pay-'$run'","requestMembershipId":"'$membership_id'","franchiseId":"'$merchant'","requestPrice":3001}'
wallet_balance_is "$membership_id" 9000 || fail "a repeated payment changed the wallet: $(cat "$work/last")"

log "a payment above the balance fails and keeps the balance, and bad payments are refused"
as_member "$membership_id" request "payment above the balance" POST "$web/api/payment/payment/request" "$(hex 16)" \
  '{"requestId":"smoke-overpay-'$run'","requestMembershipId":"'$membership_id'","franchiseId":"'$merchant'","requestPrice":9001}'
[ "$(json_field paymentStatus)" = FAILED ] || fail "a payment above the balance answered $(response)"
wallet_balance_is "$membership_id" 9000 || fail "a failed payment moved the wallet: $(cat "$work/last")"
for amount in -1000 0 10000001 1.5; do
  as_member "$membership_id" expect "a payment of $amount" 400 POST "$web/api/payment/payment/request" "$(hex 16)" \
    '{"requestId":"smoke-bad-'$(hex 8)'","requestMembershipId":"'$membership_id'","franchiseId":"'$merchant'","requestPrice":'$amount'}'
  [ "$(json_field error)" = INVALID_AMOUNT ] || fail "a payment of $amount answered $(response)"
done
as_member "$membership_id" expect "a payment to a member that is not corporate" 400 POST "$web/api/payment/payment/request" "$(hex 16)" \
  '{"requestId":"smoke-personal-'$run'","requestMembershipId":"'$membership_id'","franchiseId":"'$receiver'","requestPrice":1000}'
[ "$(json_field error)" = INVALID_MERCHANT ] || fail "a payment to a personal member answered $(response)"

refresh_status() {
  printf '%s' "$1" >"$work/refresh-token"
  curl -sS -o "$work/body" -w '%{http_code}' --max-time 30 -d grant_type=refresh_token -d client_id=jaypay-admin-console \
    --data-urlencode "refresh_token@$work/refresh-token" "$admin/realms/staff/protocol/openid-connect/token" 2>"$work/curl-error" || true
}

keycloak_admin_sign_in() {
  sed -n 's/^KEYCLOAK_ADMIN_PASSWORD=//p' "$env_file" | tr -d '\n' >"$work/keycloak-admin-password"
  curl -sS --fail-with-body --max-time 30 -d grant_type=password -d client_id=admin-cli -d username=admin \
    --data-urlencode "password@$work/keycloak-admin-password" \
    "$keycloak/realms/master/protocol/openid-connect/token" >"$work/body" 2>"$work/curl-error" ||
    fail "the Keycloak admin sign in on $keycloak failed: $(response)"
  json_field access_token >"$work/keycloak-admin"
}

as_keycloak_admin() { as "$(cat "$work/keycloak-admin")" "$@"; }

failures_counted() {
  as_keycloak_admin call GET "$keycloak/admin/realms/staff/attack-detection/brute-force/users/$1" "$(hex 16)"
  failures=$(json_field numFailures)
  observed "Keycloak counted ${failures:-no} failures after $2 wrong passwords"
  [ "${failures:-0}" -ge "$2" ]
}

create_staff() {
  local username=$1 password=$2 role=$3 id
  keycloak_admin_sign_in
  as_keycloak_admin expect "creation of the Keycloak user $username" 201 POST "$keycloak/admin/realms/staff/users" "$(hex 16)" \
    '{"username":"'$username'","enabled":true,"firstName":"Smoke","lastName":"Test","email":"'$username'@staff.jaypay.localhost","emailVerified":true}'
  as_keycloak_admin request "lookup of the Keycloak user $username" GET "$keycloak/admin/realms/staff/users?exact=true&username=$username" "$(hex 16)"
  id=$(json_field 0.id)
  [ -n "$id" ] || fail "the Keycloak user $username was not found: $(response)"
  smoke_users+=("$id")
  as_keycloak_admin expect "a weak password for $username" 400 PUT "$keycloak/admin/realms/staff/users/$id/reset-password" "$(hex 16)" \
    '{"type":"password","value":"weak","temporary":false}'
  as_keycloak_admin expect "the password of $username" 204 PUT "$keycloak/admin/realms/staff/users/$id/reset-password" "$(hex 16)" \
    '{"type":"password","value":"'$password'","temporary":false}'
  as_keycloak_admin request "the realm role $role" GET "$keycloak/admin/realms/staff/roles/$role" "$(hex 16)"
  as_keycloak_admin expect "the role $role for $username" 204 POST "$keycloak/admin/realms/staff/users/$id/role-mappings/realm" "$(hex 16)" \
    "[$(cat "$work/body")]"
  created_staff=$id
}

log "the running realms hold the settings of their realm files and no placeholder"
keycloak_admin_sign_in
python3 "$root/scripts/stack/realm_check.py" "$keycloak" "$work/keycloak-admin" "$root/infra/docker/keycloak/import" >"$work/realm-check" 2>&1 ||
  fail "the running realms differ from infra/docker/keycloak/import: $(tr '\n' ' ' <"$work/realm-check")"

log "the customer site forwards only the requests its screens make"
for refused in \
  "POST $web/api/payment/payment/finish-settlement" \
  "POST $web/api/banking/banking/firmbanking/request" \
  "POST $web/api/money/money/increase" \
  "GET $web/api/money/metrics" \
  "GET $web/api/membership/health" \
  "GET $web/api/money/v3/api-docs" \
  "GET $web/api/payment/swagger-ui/index.html" \
  "PUT $web/api/membership/memberships/$membership_id" \
  "GET $web/api/membership/memberships/$membership_id;jsessionid=x"; do
  read -r method url <<<"$refused"
  expect "$method ${url#"$web"} through the customer site" 404 "$method" "$url" "$(hex 16)" '{}'
done
for climbing in \
  "$web/api/membership/memberships/$membership_id/..%2F..%2Fhealth" \
  "$web/api/money/money/..%2Fmetrics"; do
  expect "GET ${climbing#"$web"}, which the gateway redirects to the path without the climb, a path refused above," 307 GET "$climbing" "$(hex 16)"
done

log "a customer signs in through Keycloak on the customer site, and the token names the member"
request "the customer realm through the customer site" GET "$web/realms/customer/.well-known/openid-configuration" "$(hex 16)"
[ "$(json_field issuer)" = "$web/realms/customer" ] || fail "the customer realm names the issuer $(json_field issuer)"
for realm in master staff; do
  expect "the $realm realm through the customer site" 404 GET "$web/realms/$realm/.well-known/openid-configuration" "$(hex 16)"
done
member_tokens "$membership_id"
customer_access=$(member_token "$membership_id")
[ "$(token_claim "$customer_access" membership_id)" = "$membership_id" ] ||
  fail "the token of member $membership_id names the member $(token_claim "$customer_access" membership_id)"
[ "$(token_claim "$customer_access" iss)" = "$web/realms/customer" ] ||
  fail "the token of member $membership_id was issued by $(token_claim "$customer_access" iss)"
sign_in_status=0
sign_in_customer "smoke-$run@example.com" "Wrong-$(hex 8)-Pass-1!" || sign_in_status=$?
[ "$sign_in_status" = 3 ] || fail "a wrong customer password was not refused, the sign in exited $sign_in_status"
for gone in login refresh-token token-validate auth; do
  expect "the old customer $gone" 404 POST "$web/api/membership/memberships/$gone" "$(hex 16)" '{}'
done

log "the customer site turns away a request without a customer token"
own_url="$web/api/membership/memberships/$membership_id"
expect "member lookup without a token" 401 GET "$own_url" "$(hex 16)"
[ "$(json_field error)" = UNAUTHENTICATED ] || fail "member lookup without a token answered $(response)"
as "not-a-token" expect "member lookup with a text that is no token" 401 GET "$own_url" "$(hex 16)"
forged_member=$membership_id
expect "member lookup without a token that names the member itself" 401 GET "$own_url" "$(hex 16)"
forged_member=""
as "$(member_token "$membership_id" id_token)" call GET "$own_url" "$(hex 16)"
case "$http_status" in
  401 | 403) ;;
  *) fail "member lookup with an ID token returned HTTP $http_status: $(response)" ;;
esac
python3 "$root/scripts/stack/sign_in.py" "$web" customer jaypay-partner-site "$(cat "$work/member-$membership_id.email")" "$partner/callback/oidc" \
  <<<"$customer_password" >"$work/partner-tokens" 2>"$work/partner-refusal" ||
  fail "sign in of member $membership_id with the client jaypay-partner-site was refused: $(cat "$work/partner-refusal")"
partner_access=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["access_token"])' "$work/partner-tokens")
[ "$(token_claim "$partner_access" azp)" = jaypay-partner-site ] ||
  fail "the sign in with the client jaypay-partner-site gave a token of $(token_claim "$partner_access" azp)"
as "$partner_access" call GET "$own_url" "$(hex 16)"
case "$http_status" in
  401 | 403) ;;
  *) fail "member lookup with an access token of the client jaypay-partner-site returned HTTP $http_status: $(response)" ;;
esac
printf '%s' "$customer_password" >"$work/other-client-password"
other_client_status=$(curl -sS -o "$work/body" -w '%{http_code}' --max-time 20 "$web/realms/customer/protocol/openid-connect/token" \
  --data-urlencode grant_type=password --data-urlencode client_id=admin-cli \
  --data-urlencode "username=$(cat "$work/member-$membership_id.email")" \
  --data-urlencode "password@$work/other-client-password" 2>"$work/curl-error") || true
rm -f "$work/other-client-password"
[ -z "$(json_field access_token)" ] || fail "the customer realm gave the client admin-cli a token for a password"
[ "$other_client_status" = 400 ] && [ "$(json_field error)" = unauthorized_client ] ||
  fail "a password grant for the client admin-cli of the customer realm returned HTTP $other_client_status instead of 400 unauthorized_client: $(response)"
log "the customer realm gives no token to another client for a password"
request "the partner test site" GET "$partner/" "$(hex 16)"
request "the discovery document of the partner realm" GET "$partner/realms/partner/.well-known/openid-configuration" "$(hex 16)"
[ "$(json_field issuer)" = "$partner/realms/partner" ] || fail "the partner realm names the issuer $(json_field issuer) instead of $partner/realms/partner"
expect "a member lookup through the partner site" 404 GET "$partner/api/membership/memberships/$membership_id" "$(hex 16)"
expect "the customer realm through the partner site" 404 GET "$partner/realms/customer/.well-known/openid-configuration" "$(hex 16)"
request "the SAML descriptor of the customer realm" GET "$web/realms/customer/protocol/saml/descriptor" "$(hex 16)"
log "the partner test site serves its own realm and reaches no JayPay service"
for site in "${sites[@]}"; do
  read -r app url <<<"$site"
  site_headers_hold "$app" "$url"
done
log "each site forbids framing and other origins, keeps its page fresh, caches its assets and answers 404 for an asset it does not have"
expect "a member lookup through the developer site" 404 GET "$developers/api/membership/memberships/$membership_id" "$(hex 16)"
if [ -n "$shop" ]; then
  request "the products of the demo shop" GET "$shop/api/products" "$(hex 16)"
  expect "a member lookup through the demo shop" 404 GET "$shop/api/membership/memberships/$membership_id" "$(hex 16)"
  log "the demo shop answers from its own server, and neither it nor the developer site reaches a JayPay service"
else
  log "this environment runs no demo shop, and the developer site reaches no JayPay service"
fi
as_member "$membership_id" request "member lookup of the member itself" GET "$own_url" "$(hex 16)"
[ "$(json_field membershipId)" = "$membership_id" ] || fail "member lookup of the member itself answered $(response)"

log "a customer reads and changes only their own data"
not_yours() {
  local what=$1
  shift
  as_member "$membership_id" expect "$what" 403 "$@"
  [ "$(json_field error)" = NOT_YOUR_MEMBERSHIP ] || fail "$what answered $(response)"
}
not_yours "member lookup of another member" GET "$web/api/membership/memberships/$receiver" "$(hex 16)"
not_yours "the bank account of another member" GET "$web/api/banking/banking/account/$receiver" "$(hex 16)"
not_yours "a bank account for another member" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$receiver'","bankName":"Shinhan Bank","bankAccountNumber":"7002-'$run'","valid":true}'
not_yours "the balance of another member" POST "$web/api/money/money/member-money" "$(hex 16)" '{"targetMembershipIds":["'$receiver'"]}'
not_yours "the balances of the member and another" POST "$web/api/money/money/member-money" "$(hex 16)" \
  '{"targetMembershipIds":["'$membership_id'","'$receiver'"]}'
not_yours "a top-up of another member" POST "$web/api/money/money/increase-eda" "$(hex 16)" \
  '{"requestId":"smoke-not-yours-'$run'","targetMembershipId":"'$receiver'","amount":1000}'
not_yours "a remittance out of the wallet of another member" POST "$web/api/remittance/remittance/request" "$(hex 16)" \
  '{"requestId":"smoke-not-yours-remit-'$run'","fromMembershipId":"'$receiver'","toMembershipId":"'$membership_id'","remittanceType":0,"amount":1000}'
not_yours "a payment out of the wallet of another member" POST "$web/api/payment/payment/request" "$(hex 16)" \
  '{"requestId":"smoke-not-yours-pay-'$run'","requestMembershipId":"'$receiver'","franchiseId":"'$merchant'","requestPrice":1000}'
forged_member=$receiver
not_yours "member lookup of another member with a header that names that member" GET "$web/api/membership/memberships/$receiver" "$(hex 16)"
forged_member=""
wallet_balance_is "$receiver" 4000 || fail "a refused request moved the wallet of another member: $(cat "$work/last")"
wallet_balance_is "$membership_id" 9000 || fail "a refused request moved the wallet of the member: $(cat "$work/last")"

log "a customer reads their own history and the names of other members, and no other member's history"
lists() {
  python3 - "$work/body" "$@" <<'PY' 2>/dev/null
import json, sys
entries = json.load(open(sys.argv[1]))
if isinstance(entries, dict):
    [entries] = [value for value in entries.values() if isinstance(value, list)]
wanted = dict(pair.split("=", 1) for pair in sys.argv[2:])
sys.exit(0 if any(all(str(entry.get(key)) == value for key, value in wanted.items()) for entry in entries) else 1)
PY
}
names_only() {
  python3 - "$work/body" <<'PY' 2>/dev/null
import json, sys
entries = json.load(open(sys.argv[1]))["merchants"]
sys.exit(0 if entries and all(set(entry) == {"membershipId", "name", "corp"} for entry in entries) else 1)
PY
}
as_member "$membership_id" request "the top-ups of the member" GET "$web/api/money/money/top-ups/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-site-$run" amount=2000 status=SUCCEEDED || fail "the top-ups of the member lack the top-up through the customer site: $(response)"
lists "requestId=smoke-saga-$run" amount=10000 status=SUCCEEDED || fail "the top-ups of the member lack the saga top-up: $(response)"
! lists "requestId=smoke-overdraw-$run" || fail "the top-ups of the member list a decrease: $(response)"
as_member "$membership_id" request "the remittances of the member" GET "$web/api/remittance/remittance/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-remit-$run" "toMembershipId=$receiver" remittanceStatus=COMPLETED || fail "the remittances of the member lack the one sent: $(response)"
as_member "$receiver" request "the remittances of the receiver" GET "$web/api/remittance/remittance/$receiver?size=200" "$(hex 16)"
lists "requestId=smoke-remit-$run" "fromMembershipId=$membership_id" remittanceStatus=COMPLETED || fail "the remittances of the receiver lack the one received: $(response)"
lists "requestId=smoke-bank-remit-$run" toBankName="Shinhan Bank" || fail "the remittances of the receiver lack the bank remittance: $(response)"
as_member "$membership_id" request "the payments of the member" GET "$web/api/payment/payment/history/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-pay-$run" "franchiseId=$merchant" paymentStatus=PAID || lists "requestId=smoke-pay-$run" "franchiseId=$merchant" paymentStatus=SETTLED ||
  fail "the payments of the member lack the payment: $(response)"
not_yours "the top-ups of another member" GET "$web/api/money/money/top-ups/$receiver" "$(hex 16)"
not_yours "the remittances of another member" GET "$web/api/remittance/remittance/$receiver" "$(hex 16)"
not_yours "the payments of another member" GET "$web/api/payment/payment/history/$receiver" "$(hex 16)"
as_member "$membership_id" request "the merchants" GET "$web/api/membership/memberships/merchants?ids=$merchant,$receiver" "$(hex 16)"
lists "membershipId=$merchant" "name=Smoke Merchant" corp=True || fail "the merchants lack the smoke merchant: $(response)"
! lists "membershipId=$receiver" || fail "the merchants list a member that is not corporate: $(response)"
names_only || fail "the merchants answer more than an ID, a name and a corporate flag: $(response)"
as_member "$membership_id" request "the name of another member" GET "$web/api/membership/memberships/$receiver/name" "$(hex 16)"
[ "$(json_field name)/$(json_field corp)" = "Smoke Receiver/False" ] || fail "the name of another member answered $(response)"
! json_has email && ! json_has address || fail "the name of another member answered more than the name: $(response)"
as_member "$membership_id" expect "the name of a member that does not exist" 404 GET "$web/api/membership/memberships/9$(date +%s)/name" "$(hex 16)"
[ "$(json_field error)" = MEMBERSHIP_NOT_FOUND ] || fail "the name of a member that does not exist answered $(response)"

log "a sign-up is refused for an email that has an account, for a weak password, without one and for a corporate account"
refused_sign_up() {
  local what=$1 status=$2 error=$3 email=$4 password=$5
  smoke_customers+=("$email")
  expect "$what" "$status" POST "$web/api/membership/memberships" "$(hex 16)" \
    '{"name":"Smoke Twice","email":"'"$email"'"'"$password"',"address":"'"$region"'","corp":false}'
  [ "$(json_field error)" = "$error" ] || fail "$what answered $(response)"
}
refused_sign_up "a sign-up with the email of a member" 409 EMAIL_TAKEN "smoke-$run@example.com" ',"password":"'"$customer_password"'"'
refused_sign_up "a sign-up with a weak password" 400 PASSWORD_REFUSED "smoke-weak-$run@example.com" ',"password":"password"'
refused_sign_up "a sign-up without a password" 400 PASSWORD_REQUIRED "smoke-none-$run@example.com" ''
smoke_customers+=("smoke-corporate-$run@example.com")
expect "a corporate sign-up through the customer site" 403 POST "$web/api/membership/memberships" "$(hex 16)" \
  '{"name":"Smoke Corporate","email":"smoke-corporate-'"$run"'@example.com","password":"'"$customer_password"'","address":"'"$region"'","corp":true}'
[ "$(json_field error)" = CORPORATE_BY_STAFF ] || fail "a corporate sign-up through the customer site answered $(response)"
sign_in_status=0
sign_in_customer "smoke-weak-$run@example.com" "password" || sign_in_status=$?
[ "$sign_in_status" = 3 ] || fail "a refused sign-up left an account that signs in, the sign in exited $sign_in_status"

log "staff sign in through Keycloak with the authorization code flow and PKCE"
sign_in_default_staff ADMIN
sign_in_default_staff OPERATOR
sign_in_default_staff VIEWER
viewer_id_token=$(staff_token id_token)
viewer_refresh=$(staff_token refresh_token)

log "the admin console no longer signs staff in itself and keeps the master realm away"
expect "the old staff sign-in" 404 POST "$admin/api/auth/staff/sign-in" "$(hex 16)" '{}'
expect "the master realm through the admin console" 404 GET "$admin/realms/master/.well-known/openid-configuration" "$(hex 16)"

log "the admin console turns away a request without a staff token"
member_url="$admin/api/membership/memberships/$membership_id"
expect "admin member lookup without a token" 401 GET "$member_url" "$(hex 16)"
[ "$(json_field error)" = UNAUTHENTICATED ] || fail "admin member lookup without a token answered $(response)"
as_member "$membership_id" expect "admin member lookup with a customer token" 401 GET "$member_url" "$(hex 16)"

log "a viewer reads every screen but writes nothing"
gate_trace=$(hex 16)
as_staff VIEWER request "admin member lookup by a viewer" GET "$member_url" "$gate_trace"
[ "$(json_field membershipId)" = "$membership_id" ] || fail "admin member lookup returned $(response)"
! json_has refreshToken || fail "admin member lookup answered with a refresh token: $(response)"
member=$(python3 -c 'import json, sys; member = json.load(open(sys.argv[1])); member.update(reasonCode="CUSTOMER_REQUEST", reason="The smoke test edits a member"); print(json.dumps(member))' "$work/body")
as_staff VIEWER request "settlement list for a viewer" GET "$admin/api/payment/payment/normal-status?size=200" "$(hex 16)"
as_staff VIEWER expect "member edit by a viewer" 403 PUT "$member_url" "$(hex 16)" "$member"
[ "$(json_field error)" = FORBIDDEN ] || fail "member edit by a viewer answered $(response)"
for role in VIEWER OPERATOR; do
  as_staff "$role" expect "settling a payment by hand as $role" 404 POST "$admin/api/payment/payment/finish-settlement" "$(hex 16)" \
    '{"paymentId":"'$payment_id'"}'
done

log "a viewer finds a member in the member list and reads the wallet, the bank account and the history of the member"
staff_members="$admin/api/membership/memberships"
member_page_holds() {
  python3 - "$work/body" "$@" <<'PY' 2>/dev/null
import json, sys
page = json.load(open(sys.argv[1]))
members = page["members"]
wanted = {"membershipId": sys.argv[2], "name": sys.argv[3]}
fields_only = all(set(member) == {"membershipId", "name", "corp", "valid"} for member in members)
first = len(sys.argv) > 4 and sys.argv[4] == "first"
found = members[:1] if first else members
sys.exit(0 if fields_only and any(all(member.get(k) == v for k, v in wanted.items()) for member in found) else 1)
PY
}
as_staff VIEWER request "the member list searched by member id" GET "$staff_members?search=$membership_id" "$(hex 16)"
member_page_holds "$membership_id" "Smoke Tester" || fail "the member list searched by member id answered $(response)"
as_staff VIEWER request "the member list searched by name" GET "$staff_members?search=smoke+tester&size=5" "$(hex 16)"
member_page_holds "$membership_id" "Smoke Tester" first || fail "the member list searched by name does not start with member $membership_id: $(response)"
[ "$(json_field size)" = 5 ] || fail "the member list searched by name answered the page size $(json_field size)"
! grep -q -e "smoke-$run@" -e "$region" "$work/body" || fail "the member list shows an email or an address: $(response)"
as_staff VIEWER request "the balance of the member for a viewer" POST "$admin/api/money/money/member-money" "$(hex 16)" '{"targetMembershipIds":["'$membership_id'"]}'
[ "$(json_field 0.membershipId)" = "$membership_id" ] || fail "the balance of the member for a viewer answered $(response)"
as_staff VIEWER request "the bank account of the member for a viewer" GET "$admin/api/banking/banking/account/$membership_id" "$(hex 16)"
[ "$(json_field bankAccountNumber)" = "1002-$run" ] || fail "the bank account of the member for a viewer answered $(response)"
as_staff VIEWER request "the top-ups of the member for a viewer" GET "$admin/api/money/money/top-ups/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-saga-$run" amount=10000 || fail "the top-ups of the member for a viewer lack the saga top-up: $(response)"
as_staff VIEWER request "the remittances of the member for a viewer" GET "$admin/api/remittance/remittance/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-remit-$run" "toMembershipId=$receiver" || fail "the remittances of the member for a viewer lack the one sent: $(response)"
as_staff VIEWER request "the payments of the member for a viewer" GET "$admin/api/payment/payment/history/$membership_id?size=200" "$(hex 16)"
lists "requestId=smoke-pay-$run" "franchiseId=$merchant" || fail "the payments of the member for a viewer lack the payment: $(response)"
as_staff VIEWER request "the changes of a member for a viewer" GET "$staff_members/$merchant/changes?size=2" "$(hex 16)"
[ "$(json_field changes.0.field)/$(json_field changes.0.reasonCode)/$(json_field changes.0.changedBy)" = VALID/BANK_ACCOUNT_CONFIRMED/SYSTEM ] ||
  fail "the changes of a member for a viewer lack the bank account that made it valid: $(response)"
[ "$(json_field changes.1.field)" = CORP ] && [ "$(json_field changes.1.changedBy)" = STAFF ] && [ -n "$(json_field changes.1.staff)" ] ||
  fail "the changes of a member for a viewer lack the staff member who made it corporate: $(response)"
as_member "$merchant" request "the own changes of a member" GET "$web/api/membership/memberships/$merchant/changes?size=2" "$(hex 16)"
[ "$(json_field changes.1.changedBy)" = STAFF ] && [ -z "$(json_field changes.1.staff)" ] ||
  fail "the own changes of a member name the staff member or lack the change: $(response)"
as_staff VIEWER request "the changes of the bank account of the member for a viewer" GET "$admin/api/banking/banking/account/$membership_id/changes" "$(hex 16)"
[ "$(json_field changes.0.accountAfter.bankAccountNumber)" = "****${run: -4}" ] || fail "the changes of the bank account of the member answered $(response)"
checkpoint_steps="$admin/api/money/ledger/bank-balance/checkpoints"
as_staff VIEWER request "the checkpoint of the bank balance for a viewer" GET "$admin/api/money/ledger/bank-balance/checkpoint" "$(hex 16)"
unreasoned='{"requestId":"'$(python3 -I -c 'import uuid; print(uuid.uuid4())')'","revision":'$(json_field revision)'}'
as_staff OPERATOR expect "a restart of the checkpoint of the bank balance by an operator" 403 POST "$checkpoint_steps/restart" "$(hex 16)" "$unreasoned"
as_staff ADMIN expect "a restart of the checkpoint of the bank balance by an admin without a reason" 400 POST "$checkpoint_steps/restart" "$(hex 16)" "$unreasoned"
[ "$(json_field error)" = REASON_REQUIRED ] ||
  fail "a restart of the checkpoint of the bank balance by an admin did not reach the grant of money-service: $(response)"
expect "the member list without a token" 401 GET "$staff_members" "$(hex 16)"
as_member "$membership_id" expect "the member list on the admin console with a customer token" 401 GET "$staff_members" "$(hex 16)"
as_member "$membership_id" expect "the member list on the customer site" 404 GET "$web/api/membership/memberships?search=$membership_id" "$(hex 16)"

log "a viewer follows each saga top-up step by step in the event flow"
flows="$admin/api/event-flow/flows"
expect "the event flows without a token" 401 GET "$flows" "$(hex 16)"
[ "$(json_field error)" = UNAUTHENTICATED ] || fail "the event flows without a token answered $(response)"
as_member "$membership_id" expect "the event flows with a customer token" 401 GET "$flows" "$(hex 16)"
as_staff VIEWER eventually 60 "the saga top-up smoke-saga-$run never showed every step as SUCCEEDED" flow_is RECHARGE "smoke-saga-$run" SUCCEEDED "" \
  "RECHARGE_REQUESTED MEMBERSHIP_CHECKED BANK_ACCOUNT_CHECKED BANK_CHARGED WALLET_INCREASED"
[ "$(json_field membershipId)" = "$membership_id" ] && [ "$(json_field amount)" = 10000 ] || fail "the flow smoke-saga-$run names $(response)"
as_staff VIEWER eventually 60 "the top-up smoke-wallet-$run of wallet-service never showed every step as SUCCEEDED" flow_is RECHARGE "smoke-wallet-$run" SUCCEEDED "" \
  "RECHARGE_REQUESTED MEMBERSHIP_CHECKED BANK_ACCOUNT_CHECKED BANK_CHARGED WALLET_INCREASED"
! grep -q -e "2002-$run" -e "Shinhan Bank" "$work/body" || fail "the flow smoke-wallet-$run shows the bank account: $(response)"
as_staff VIEWER eventually 60 "the saga top-up the bank refused never failed at the charge" flow_is RECHARGE "smoke-refused-$run" FAILED BANK_CHARGED \
  "RECHARGE_REQUESTED MEMBERSHIP_CHECKED BANK_ACCOUNT_CHECKED BANK_CHARGED RECHARGE_FAILED"
! grep -q -e "5002-$run" -e "smoke-refused-$run@" -e "Smoke Refused" "$work/body" || fail "the flow smoke-refused-$run shows personal data: $(response)"
as_staff VIEWER request "the failed event flows" GET "$flows?status=FAILED&size=200" "$(hex 16)"
python3 -c 'import json, sys; ids = [f["flowId"] for f in json.load(open(sys.argv[1]))["flows"]]; sys.exit(0 if sys.argv[2] in ids and sys.argv[3] not in ids else 1)' \
  "$work/body" "smoke-refused-$run" "smoke-saga-$run" || fail "the failed event flows were $(response)"
as_staff VIEWER expect "the event flow of the top-up without a bank account" 404 GET "$flows/RECHARGE/smoke-unknown-$run" "$(hex 16)"
as_staff VIEWER expect "an event flow nobody started" 404 GET "$flows/RECHARGE/smoke-nothing-$run" "$(hex 16)"

log "a viewer follows each remittance and payment step by step in the event flow"
as_staff VIEWER eventually 60 "the remittance smoke-remit-$run never showed every step as SUCCEEDED" flow_is REMITTANCE "smoke-remit-$run" SUCCEEDED "" \
  "REMITTANCE_REQUESTED SENDER_DEBITED RECEIVER_CREDITED"
[ "$(json_field membershipId)" = "$membership_id" ] && [ "$(json_field amount)" = 5000 ] || fail "the flow smoke-remit-$run names $(response)"
as_staff VIEWER eventually 60 "the remittance above the balance never failed at the sender's debit" flow_is REMITTANCE "smoke-overdraw-remit-$run" FAILED SENDER_DEBITED \
  "REMITTANCE_REQUESTED SENDER_DEBITED"
as_staff VIEWER eventually 60 "the bank remittance smoke-bank-remit-$run never showed the bank transfer" flow_is REMITTANCE "smoke-bank-remit-$run" SUCCEEDED "" \
  "REMITTANCE_REQUESTED SENDER_DEBITED BANK_TRANSFERRED"
! grep -q -e "4002-$run" -e "Shinhan Bank" "$work/body" || fail "the flow smoke-bank-remit-$run shows the bank account: $(response)"
as_staff VIEWER eventually 60 "the payment smoke-pay-$run never showed every step as SUCCEEDED" flow_is PAYMENT "smoke-pay-$run" SUCCEEDED "" \
  "PAYMENT_REQUESTED PAYER_DEBITED"
[ "$(json_field membershipId)" = "$membership_id" ] && [ "$(json_field amount)" = 3000 ] || fail "the flow smoke-pay-$run names $(response)"
as_staff VIEWER eventually 60 "the payment above the balance never failed at the payer's debit" flow_is PAYMENT "smoke-overpay-$run" FAILED PAYER_DEBITED \
  "PAYMENT_REQUESTED PAYER_DEBITED"
as_staff VIEWER eventually 60 "the payment to a personal member never failed at the request" flow_is PAYMENT "smoke-personal-$run" FAILED PAYMENT_REQUESTED \
  "PAYMENT_REQUESTED"
as_staff VIEWER request "the payment event flows" GET "$flows?flowType=PAYMENT&size=200" "$(hex 16)"
python3 -c 'import json, sys; flows = json.load(open(sys.argv[1]))["flows"]; ids = [f["flowId"] for f in flows]; sys.exit(0 if {sys.argv[2], sys.argv[3]} <= set(ids) and all(f["flowType"] == "PAYMENT" for f in flows) else 1)' \
  "$work/body" "smoke-pay-$run" "smoke-overpay-$run" || fail "the payment event flows were $(response)"
as_staff VIEWER expect "the event flows of a type nobody knows" 400 GET "$flows?flowType=TRANSFER" "$(hex 16)"
[ "$(json_field error)" = INVALID_FLOW_TYPE ] || fail "the event flows of an unknown type answered $(response)"

log "the settlement job settles the payment once the bank confirms its payout"
as_staff VIEWER eventually 90 "the settlement job never settled payment $payment_id" payment_settled "$payment_id"
payout='{"requestId":"settlement-'$payment_id'","toBankName":"Shinhan Bank","toBankAccountNumber":"3002-'$run'","moneyAmount":2910}'
request "the payout the settlement job sent, sent again" POST "$banking/banking/firmbanking/request" "$(hex 16)" "$payout"
[ "$(json_field transferStatus)" = SUCCEEDED ] || fail "the bank holds no settled payout for payment $payment_id: $(response)"
[ "$(json_field fromBankAccountNumber)" = "$company_account" ] || fail "the payout of payment $payment_id left another account than the bank transfer: $(response)"
expect "the payout id of payment $payment_id for another amount" 409 POST "$banking/banking/firmbanking/request" "$(hex 16)" \
  '{"requestId":"settlement-'$payment_id'","toBankName":"Shinhan Bank","toBankAccountNumber":"3002-'$run'","moneyAmount":2911}'
as_staff VIEWER eventually 60 "the settlement of payment $payment_id never showed every step as SUCCEEDED" flow_is SETTLEMENT "settlement-$payment_id" SUCCEEDED "" \
  "SETTLEMENT_STARTED MERCHANT_PAID_OUT PAYMENT_SETTLED"
[ "$(json_field membershipId)" = "$merchant" ] && [ "$(json_field amount)" = 2910 ] || fail "the flow settlement-$payment_id names $(response)"
! grep -q -e "3002-$run" -e "$company_account" "$work/body" || fail "the flow settlement-$payment_id shows a bank account: $(response)"

log "a viewer reads the saga top-ups of region $region"
as_staff VIEWER eventually 60 "the region total never reached 22500" region_total_is "22500"

log "an operator edits a member"
as_staff OPERATOR request "member edit by an operator" PUT "$member_url" "$(hex 16)" "$member"

log "an operator switches a merchant off, so its paid payment waits and a new one is refused, and on again at a fee of 1%"
sign_up "Smoke Shop" "smoke-shop-$run@example.com" true
shop=$signed_up
shop_url="$admin/api/payment/merchants/$shop"
shop_payment() {
  printf '{"requestId":"smoke-shop-%s-%s","requestMembershipId":"%s","franchiseId":"%s","requestPrice":1000}' "$1" "$run" "$membership_id" "$shop"
}
as_staff VIEWER expect "the merchant record of a merchant never paid" 404 GET "$shop_url" "$(hex 16)"
as_member "$membership_id" expect "a payment to a merchant without a bank account" 400 POST "$web/api/payment/payment/request" "$(hex 16)" \
  "$(shop_payment first)"
[ "$(json_field error)" = INVALID_MERCHANT ] || fail "a payment to a merchant without a bank account answered $(response)"
as_member "$shop" expect "the admission of a member without a bank account" 400 PUT "$web/api/payment/merchants/$shop/admission" "$(hex 16)" "$(admission_of "$shop")"
[ "$(json_field error)" = INVALID_MERCHANT ] || fail "the admission of a member without a bank account answered $(response)"
as_member "$shop" request "bank account registration of the shop" POST "$web/api/banking/banking/account/register" "$(hex 16)" \
  '{"membershipId":"'$shop'","bankName":"Shinhan Bank","bankAccountNumber":"3003-'$run'"}'
as_member "$membership_id" expect "a payment to a corporate member that was not admitted" 400 POST "$web/api/payment/payment/request" "$(hex 16)" \
  "$(shop_payment first)"
[ "$(json_field error)" = INVALID_MERCHANT ] || fail "a payment to a corporate member that was not admitted answered $(response)"
as_staff VIEWER expect "the merchant record of a member that was not admitted" 404 GET "$shop_url" "$(hex 16)"
apply_as_merchant "$shop"
as_staff VIEWER request "the merchant record after its admission" GET "$shop_url" "$(hex 16)"
[ "$(json_field feeRateBasisPoints)/$(json_field merchantStatus)" = 300/ACTIVE ] || fail "the admission recorded the merchant as $(response)"
as_member "$membership_id" request "the first payment to a merchant" POST "$web/api/payment/payment/request" "$(hex 16)" \
  "$(shop_payment first)"
shop_payment_id=$(json_field paymentId)
[ "$(json_field paymentStatus)" = PAID ] || fail "the first payment to a merchant answered $(response)"
as_member "$membership_id" expect "a merchant change on the customer site" 404 PUT "$web/api/payment/merchants/$shop" "$(hex 16)" \
  '{"feeRateBasisPoints":0,"merchantStatus":"ACTIVE","reasonCode":"OTHER","reason":"smoke"}'
as_staff VIEWER expect "switching a merchant off as a viewer" 403 PUT "$shop_url" "$(hex 16)" \
  '{"feeRateBasisPoints":300,"merchantStatus":"SUSPENDED","reasonCode":"OTHER","reason":"smoke"}'
as_staff OPERATOR expect "switching a merchant off without a reason" 400 PUT "$shop_url" "$(hex 16)" '{"feeRateBasisPoints":300,"merchantStatus":"SUSPENDED"}'
[ "$(json_field error)" = REVIEW_REASON_REQUIRED ] || fail "switching a merchant off without a reason answered $(response)"
as_staff OPERATOR request "switching a merchant off" PUT "$shop_url" "$(hex 16)" \
  '{"feeRateBasisPoints":300,"merchantStatus":"SUSPENDED","reasonCode":"OTHER","reason":"Smoke switches it off"}'
[ "$(json_field suspensionReason)" = "Smoke switches it off" ] || fail "the merchant switched off answered $(response)"
as_staff VIEWER request "the history of the merchant terms" GET "$shop_url/changes" "$(hex 16)"
python3 - "$work/body" <<'PY' || fail "the history of the merchant terms is $(response)"
import json, sys
changes = json.load(open(sys.argv[1]))["changes"]
assert [(c["term"], c["valueAfter"], c["changedBy"]) for c in changes] == [
    ("STATUS", "SUSPENDED", "STAFF"), ("STATUS", "ACTIVE", "SYSTEM"), ("FEE_RATE", "300", "SYSTEM")], changes
assert changes[0]["staff"] and changes[0]["reason"] == "Smoke switches it off", changes
PY
as_member "$shop" request "the history of the merchant terms on the customer site" GET "$web/api/payment/merchants/$shop/changes" "$(hex 16)"
python3 - "$work/body" <<'PY' || fail "the merchant reads the history of its terms as $(response)"
import json, sys
changes = json.load(open(sys.argv[1]))["changes"]
assert len(changes) == 3 and all(c["staff"] is None for c in changes), changes
PY
as_staff VIEWER request "the settlement list with a merchant switched off" GET "$admin/api/payment/payment/normal-status?size=200" "$(hex 16)"
! lists "paymentId=$shop_payment_id" || fail "the settlement list holds the payment of a switched-off merchant: $(response)"
as_member "$membership_id" expect "a payment to a switched-off merchant" 400 POST "$web/api/payment/payment/request" "$(hex 16)" \
  "$(shop_payment off)"
[ "$(json_field error)" = MERCHANT_SUSPENDED ] || fail "a payment to a switched-off merchant answered $(response)"
as_staff OPERATOR request "switching a merchant on at 1%" PUT "$shop_url" "$(hex 16)" \
  '{"feeRateBasisPoints":100,"merchantStatus":"ACTIVE","reasonCode":"CUSTOMER_REQUEST","reason":"Smoke switches it on at 1%"}'
as_staff VIEWER request "the settlement list with the merchant switched on again" GET "$admin/api/payment/payment/normal-status?size=200" "$(hex 16)"
if ! lists "paymentId=$shop_payment_id"; then
  as_member "$membership_id" request "the payments of the member after the merchant was switched on again" GET "$web/api/payment/payment/history/$membership_id?size=200" "$(hex 16)"
  lists "paymentId=$shop_payment_id" paymentStatus=SETTLED || fail "the payment of a merchant switched on again neither waits for its settlement nor is settled: $(response)"
fi
as_member "$membership_id" request "a payment to a merchant at 1%" POST "$web/api/payment/payment/request" "$(hex 16)" \
  "$(shop_payment on)"
[ "$(json_field fee)/$(json_field payout)" = 10/990 ] || fail "a payment to a merchant at 1% answered $(response)"

log "the merchant console reads its statistics from the query of its summary, and refuses another member"
console_period=$(python3 -c 'from datetime import datetime, timedelta, timezone; now = datetime.now(timezone.utc).replace(microsecond=0); print(f"from={(now - timedelta(days=2)).isoformat().replace("+00:00", "Z")}&to={(now + timedelta(days=1)).isoformat().replace("+00:00", "Z")}")')
console="$web/api/payment/merchants/$shop"
as_member "$shop" request "the summary on the merchant console" GET "$console/payments/summary?$console_period" "$(hex 16)"
cp "$work/body" "$work/console-summary"
as_member "$shop" request "the statistics on the merchant console" GET "$console/statistics?$console_period&unit=DAY&timeZone=Asia/Seoul" "$(hex 16)"
python3 - "$work/body" "$work/console-summary" <<'PY' || fail "the statistics do not add up to the summary: $(response)"
import json, sys
statistics, summary = json.load(open(sys.argv[1])), json.load(open(sys.argv[2]))
figures = [name for name in summary if name not in ("merchantId", "from", "to")]
assert statistics["timeZone"] == "Asia/Seoul" and statistics["unit"] == "DAY", statistics
assert all(statistics["total"][name] == summary[name] for name in figures), (statistics["total"], summary)
assert all(sum(bucket[name] for bucket in statistics["buckets"]) == summary[name] for name in figures), statistics
assert summary["count"] == 2, summary
PY
as_member "$shop" request "the statement on the merchant console" GET "$console/statement?$console_period" "$(hex 16)"
python3 - "$work/body" "$work/console-summary" <<'PY' || fail "the statement of the merchant console does not add up: $(response)"
import json, sys
statement, summary = json.load(open(sys.argv[1])), json.load(open(sys.argv[2]))
sales = [line for line in statement["lines"] if line["kind"] == "SALE"]
assert sum(line["amount"] for line in sales) == statement["sales"] == summary["sales"], statement
assert sum(line["net"] for line in statement["lines"]) == statement["net"], statement
assert len(sales) == summary["count"] and statement["fees"] == summary["grossFees"], statement
PY
for path in "statistics?$console_period" "statement?$console_period" refunds refund-controls webhook-endpoints webhook-deliveries api-keys; do
  as_member "$membership_id" expect "another member reading /merchants/$shop/${path%%\?*}" 403 GET "$console/$path" "$(hex 16)"
  [ "$(json_field error)" = NOT_YOUR_MEMBERSHIP ] || fail "another member reading /merchants/$shop/${path%%\?*} answered $(response)"
done
as_member "$membership_id" expect "another member reading the refunds of a payment of the merchant" 404 GET "$web/api/payment/payments/$shop_payment_id/refunds" "$(hex 16)"
[ "$(json_field error)" = PAYMENT_NOT_FOUND ] || fail "another member reading the refunds of a payment of the merchant answered $(response)"
as_staff VIEWER expect "the statistics on the admin console" 404 GET "$shop_url/statistics?$console_period" "$(hex 16)"

log "a merchant issues an API key, its server opens a checkout session with it, the member approves it, a second key works before the first is revoked, and a revoked key opens nothing"
keys_url="$web/api/payment/merchants/$shop/api-keys"
staff_keys_url="$admin/api/payment/merchants/$shop/api-keys"
sessions_url="$web/api/payment/checkout/sessions"
checkout_order() {
  printf '{"orderId":"smoke-order-%s-%s","amount":700,"orderName":"Smoke order","returnUrl":"https://shop.example.com/orders/done"}' "$1" "$run"
}
issue_api_key() {
  as_member "$shop" request "issuing an API key as the merchant" POST "$keys_url" "$(hex 16)" '{"scopes":["CHECKOUT"]}'
  issued_key=$(json_field key)
  issued_key_id=$(json_field keyId)
  : >"$work/body"
  case "$issued_key" in
    jp_?*) ;;
    *) fail "issuing an API key answered without a key" ;;
  esac
  [ -n "$issued_key_id" ] || fail "issuing an API key answered without a keyId"
}
approval='{"membershipId":"'$membership_id'"}'
revocation='{"reasonCode":"CUSTOMER_REQUEST","reason":"Smoke revokes the key the merchant replaced"}'
expect "a checkout session without an API key" 401 POST "$sessions_url" "$(hex 16)" "$(checkout_order first)"
[ "$(json_field error)" = INVALID_API_KEY ] || fail "a checkout session without an API key answered $(response)"
as_member "$membership_id" expect "a checkout session with a customer token in place of an API key" 401 POST "$sessions_url" "$(hex 16)" "$(checkout_order first)"
[ "$(json_field error)" = INVALID_API_KEY ] || fail "a checkout session with a customer token answered $(response)"
as_staff OPERATOR expect "creating an API key on the admin console" 404 POST "$staff_keys_url" "$(hex 16)" "$revocation"
issue_api_key
api_key=$issued_key
api_key_id=$issued_key_id
as_staff VIEWER request "the API keys of the merchant for a viewer" GET "$staff_keys_url?size=200" "$(hex 16)"
! grep -q -F "$api_key" "$work/body" || fail "the list of API keys shows a key"
grep -q "\"keyId\":$api_key_id," "$work/body" || fail "the list of API keys lacks the new key: $(response)"
as "$api_key" request "a checkout session" POST "$sessions_url" "$(hex 16)" "$(checkout_order first)"
session_id=$(json_field sessionId)
[ "$(json_field status)/$(json_field merchantId)/$(json_field amount)" = "OPEN/$shop/700" ] || fail "a checkout session answered $(response)"
session_url="$web/api/payment/payment/checkout/$session_id"
expect "the checkout session without a customer token" 401 GET "$session_url" "$(hex 16)"
[ "$(json_field error)" = UNAUTHENTICATED ] || fail "the checkout session without a customer token answered $(response)"
as_member "$membership_id" request "the checkout session for the checkout screen" GET "$session_url" "$(hex 16)"
[ "$(json_field status)/$(json_field orderName)" = "OPEN/Smoke order" ] || fail "the checkout screen read $(response)"
as_member "$receiver" expect "approving a checkout session in the name of another member" 403 POST "$session_url/approve" "$(hex 16)" "$approval"
[ "$(json_field error)" = NOT_YOUR_MEMBERSHIP ] || fail "approving in the name of another member answered $(response)"
call POST "$money/money/member-money" "$(hex 16)" '{"targetMembershipIds":["'"$membership_id"'"]}'
before_checkout=$(json_field 0.balance)
[ -n "$before_checkout" ] || fail "the wallet before the checkout answered HTTP $http_status: $(response)"
as_member "$membership_id" request "approving the checkout session" POST "$session_url/approve" "$(hex 16)" "$approval"
checkout_payment=$(json_field paymentId)
[ "$(json_field status)" = PAID ] && [ -n "$checkout_payment" ] || fail "approving the checkout session answered $(response)"
as_member "$membership_id" request "approving the checkout session again" POST "$session_url/approve" "$(hex 16)" "$approval"
[ "$(json_field status)/$(json_field paymentId)" = "PAID/$checkout_payment" ] || fail "approving the checkout session again answered $(response)"
eventually 30 "the checkout never took 700 from the wallet once" wallet_balance_is "$membership_id" $((before_checkout - 700))
as "$api_key" request "the checkout session for the server of the merchant" GET "$sessions_url/$session_id" "$(hex 16)"
[ "$(json_field status)/$(json_field paymentId)" = "PAID/$checkout_payment" ] || fail "the server of the merchant read $(response)"
issue_api_key
next_api_key=$issued_key
as "$next_api_key" request "the checkout session with the key that replaces the first, before the first is revoked" GET "$sessions_url/$session_id" "$(hex 16)"
[ "$(json_field status)" = PAID ] || fail "the key that replaces the first read $(response)"
as "$api_key" request "the checkout session with the first key while both are valid" GET "$sessions_url/$session_id" "$(hex 16)"
as_staff VIEWER expect "revoking an API key as a viewer" 403 DELETE "$staff_keys_url/$api_key_id" "$(hex 16)" "$revocation"
[ "$(json_field error)" = FORBIDDEN ] || fail "revoking an API key as a viewer answered $(response)"
as_staff OPERATOR expect "revoking an API key without a reason" 400 DELETE "$staff_keys_url/$api_key_id" "$(hex 16)"
[ "$(json_field error)" = REVIEW_REASON_REQUIRED ] || fail "revoking an API key without a reason answered $(response)"
as_staff OPERATOR request "revoking the first API key" DELETE "$staff_keys_url/$api_key_id" "$(hex 16)" "$revocation"
[ -n "$(json_field revokedAt)" ] || fail "revoking the API key answered $(response)"
as "$api_key" expect "a checkout session with a revoked key" 401 POST "$sessions_url" "$(hex 16)" "$(checkout_order second)"
[ "$(json_field error)" = INVALID_API_KEY ] || fail "a checkout session with a revoked key answered $(response)"
as "$api_key" expect "reading a checkout session with a revoked key" 401 GET "$sessions_url/$session_id" "$(hex 16)"
as "$next_api_key" request "the checkout session with the key that replaced the revoked one" GET "$sessions_url/$session_id" "$(hex 16)"
[ "$(json_field status)/$(json_field paymentId)" = "PAID/$checkout_payment" ] || fail "the key that replaced the revoked one read $(response)"
as_member "$shop" request "the history of the API keys of the merchant" GET "$web/api/payment/merchants/$shop/api-key-changes" "$(hex 16)"
python3 - "$work/body" "$api_key_id" <<'PY' || fail "the history of the API keys does not say who issued and revoked the key: $(response)"
import json, sys
changes = [change for change in json.load(open(sys.argv[1]))["changes"] if change["keyId"] == int(sys.argv[2])]
assert [(change["action"], change["changedBy"]) for change in changes] == [("REVOKED", "STAFF"), ("ISSUED", "MEMBER")], changes
assert all(change["staff"] is None for change in changes), changes
PY

log "the bank and the clearing accounts hold the wallets, the payables of the merchants and the fee revenue, by the ledger of money-service"
request "the ledger reconciliation" GET "$money/ledger/reconciliation" "$(hex 16)"
python3 - "$work/body" <<'PY' || fail "the ledger does not reconcile the wallets with the bank: $(response)"
import json, sys
ledger = json.load(open(sys.argv[1]))
held = (ledger["bank"] + ledger["directTopUpClearing"]["balance"] + ledger["paidAheadOfBank"]
        + ledger["merchantReceivables"] + ledger["adjustments"])
owed = (ledger["walletBalances"] + ledger["merchantPayables"] + ledger["feeRevenue"]
        + ledger["bankTransferClearing"]["balance"] + ledger["rechargeSuspense"]["balance"])
assert held == owed, ledger
assert ledger["directTopUpClearing"]["balance"] >= 0, ledger
assert ledger["wallets"] == ledger["walletBalances"] and ledger["difference"] == 0, ledger
assert ledger["unbalancedEntries"] == 0 and ledger["mismatchedWalletCount"] == 0, ledger
PY

log "the events of each wallet give the balance that the wallet recorded with them"
request "the check of the wallet events" GET "$money/ledger/wallet-events/mismatches?size=200" "$(hex 16)"
[ "$(json_field mismatchedWalletCount)" = 0 ] || fail "the events of a wallet do not give its balance: $(response)"
[ "$(json_field walletsNotMatchingTheJournalCount)" = 0 ] || fail "the events of a wallet and the lines of its account differ: $(response)"

log "the settlement site opens each view to its role and groups, and only a settlement manager stops and lifts the payouts"
request "the settlement site" GET "$settlement/" "$(hex 16)"
as_settlement SETTLEMENT_VIEWER request "the payout stop for a settlement viewer in finance" GET "$settlement/api/payment/settlement/payout-stop" "$(hex 16)"
[ "$(json_field stopped)" = False ] || fail "settlement stopped its payouts on a ledger that reconciles: $(response)"
[ "$(token_claim "$signed_in" groups)" = finance ] || fail "the default settlement viewer is in the groups $(token_claim "$signed_in" groups)"
as "$signed_in" request "the merchants whose payouts are stopped for a settlement viewer in finance" GET "$settlement/api/payment/settlement/payout-stop/merchants?size=200" "$(hex 16)"
python3 -c 'import json, sys; sys.exit(len(json.load(open(sys.argv[1]))["stops"]))' "$work/body" || fail "a merchant has its payouts stopped on a stack nobody stopped: $(response)"
as "$signed_in" expect "stopping the payouts as a settlement viewer" 403 POST "$settlement/api/payment/settlement/payout-stop" "$(hex 16)" '{"reasonCode":"OTHER","reason":"smoke"}'
as "$signed_in" expect "the payouts for a settlement viewer" 403 GET "$settlement/api/payment/settlement/payouts?status=PAID&size=200" "$(hex 16)"
[ "$(json_field error)" = FORBIDDEN ] || fail "the payouts for a settlement viewer answered $(response)"
as "$signed_in" expect "lifting the payout stop as a settlement viewer" 403 POST "$settlement/api/payment/settlement/payout-stop/lift" "$(hex 16)" '{"reasonCode":"OTHER","reason":"smoke"}'
as_settlement SETTLEMENT_OPERATOR request "the payouts for a settlement operator in merchant operations" GET "$settlement/api/payment/settlement/payouts?status=PAID&size=200" "$(hex 16)"
as "$signed_in" expect "the payout stop for a settlement operator in merchant operations" 403 GET "$settlement/api/payment/settlement/payout-stop" "$(hex 16)"
as "$signed_in" expect "the reconciliation schedule for a settlement operator in merchant operations" 403 GET "$settlement/api/payment/settlement/merchant-reconciliation/schedule" "$(hex 16)"
as_settlement SETTLEMENT_MANAGER expect "lifting the payout stop while none is in force" 409 POST "$settlement/api/payment/settlement/payout-stop/lift" "$(hex 16)" '{"reasonCode":"OTHER","reason":"smoke","commandKey":"smoke-lift-'"$(hex 8)"'","blockId":1}'
[ "$(json_field error)" = PAYOUTS_NOT_STOPPED ] || fail "lifting no payout stop as a settlement manager answered $(response)"
as "$signed_in" expect "lifting the payout stop of a merchant nobody stopped" 409 POST "$settlement/api/payment/settlement/payout-stop/lift" "$(hex 16)" '{"reasonCode":"OTHER","reason":"smoke","merchantId":"1","commandKey":"smoke-lift-'"$(hex 8)"'","blockId":1}'
[ "$(json_field error)" = PAYOUTS_NOT_STOPPED ] || fail "lifting no payout stop of a merchant as a settlement manager answered $(response)"
expect "the payout stop without a token" 401 GET "$settlement/api/payment/settlement/payout-stop" "$(hex 16)"
for role in ADMIN OPERATOR VIEWER; do
  as_settlement "$role" expect "the payout stop for the admin console role $role" 403 GET "$settlement/api/payment/settlement/payout-stop" "$(hex 16)"
done
as_staff ADMIN expect "the payout stop with a token of the admin console" 403 GET "$settlement/api/payment/settlement/payout-stop" "$(hex 16)"
as "$signed_in" expect "the payout stop through the admin console" 404 GET "$admin/api/payment/settlement/payout-stop" "$(hex 16)"
as "$signed_in" expect "lifting the payout stop through the admin console" 404 POST "$admin/api/payment/settlement/payout-stop/lift" "$(hex 16)" '{"reasonCode":"OTHER","reason":"smoke"}'

log "the reports of the settlement site read the copies in ClickHouse, say as of when, and give the numbers of PostgreSQL"
as_settlement SETTLEMENT_VIEWER eventually 240 "ClickHouse copied every table of the reports from PostgreSQL" copies_are_current
sign_in_settlement SETTLEMENT_VIEWER
reports_viewer=$signed_in
eventually 240 "the reports give the numbers of PostgreSQL" reports_match_postgres
as "$reports_viewer" request "the sales report" GET "$settlement/api/payment/settlement/reports/sales" "$(hex 16)"
[ "$(json_field state)" = CURRENT ] && [ -n "$(json_field copiedAt)" ] && [ "$(json_field ageSeconds)" -le 180 ] ||
  fail "the sales report does not say as of when its copies are: $(response)"
as "$reports_viewer" expect "a report over more than a year" 400 GET "$settlement/api/payment/settlement/reports/sales?from=2020-01-01" "$(hex 16)"
expect "the reports without a token" 401 GET "$settlement/api/payment/settlement/reports/copies" "$(hex 16)"
as "$reports_viewer" expect "the reports through the admin console" 404 GET "$admin/api/payment/settlement/reports/copies" "$(hex 16)"
[ "$(as_grafana_reader "SELECT count() FROM settlement.payment")" != 200 ] || fail "the grafana user read the payments of the settlement reports: $(response)"

log "signing out ends the Keycloak session and its refresh token"
call GET "$admin/realms/staff/protocol/openid-connect/logout?client_id=jaypay-admin-console&id_token_hint=$viewer_id_token&post_logout_redirect_uri=$admin%2Fsigned-out" "$(hex 16)"
[ "$http_status" = 302 ] || fail "sign out returned HTTP $http_status: $(response)"
[ "$(refresh_status "$viewer_refresh")" = 400 ] || fail "the refresh token still worked after sign out: $(response)"

if [ "$stack" = compose ]; then
  log "Compose publishes no service port on the host"
  while read -r port; do
    ! curl -s -o /dev/null --max-time 3 "http://127.0.0.1:$port/" || fail "a service answered on host port $port"
  done < <(seq 8081 8087; echo 8093)
fi

log "no service port, and neither site, serves health, metrics or the OpenAPI pages, and Prometheus scrapes the management port"
for service_url in "${service_urls[@]}"; do
  call GET "$service_url/no-such-path" "$(hex 16)"
  unmapped=$http_status
  case "$unmapped" in
    401 | 404) ;;
    *) fail "an unknown path on $service_url returned HTTP $unmapped: $(response)" ;;
  esac
  for path in /health /metrics /v3/api-docs /swagger-ui/index.html; do
    expect "$path on $service_url" "$unmapped" GET "$service_url$path" "$(hex 16)"
  done
done
expect "the health of a service behind the console without a token" 404 GET "$admin/api/membership/health" "$(hex 16)"
as_staff ADMIN expect "the health of a service behind the console" 404 GET "$admin/api/membership/health" "$(hex 16)"
as_staff ADMIN expect "the API docs of a service behind the console" 404 GET "$admin/api/payment/v3/api-docs" "$(hex 16)"
eventually 60 "Prometheus does not scrape every service on port $management_port" targets_up
log "$(cat "$work/last")"
if [ "$stack" = kubernetes ]; then
  log "Prometheus scrapes the rate limit counters of every proxy of the gateway"
  eventually 60 "Prometheus does not scrape the gateway" gateway_scraped
  log "$(cat "$work/last")"
fi

log "PostgreSQL keeps at least a fifth of its memory limit free of what the kernel cannot reclaim, the cache of the files it read left out"
read -r postgres_memory_percent postgres_cache_percent <<<"$(postgres_memory_percent)" && [ -n "$postgres_cache_percent" ] || fail "could not read the memory of the postgres container"
[ "$postgres_memory_percent" -le 80 ] || fail "PostgreSQL uses $postgres_memory_percent% of its memory limit besides $postgres_cache_percent% for the cache of its files"
log "PostgreSQL uses $postgres_memory_percent% of its memory limit besides $postgres_cache_percent% for the cache of its files"

log "a staff account made in Keycloak signs in, and once disabled it can no longer sign in or refresh"
new_staff="smoke-$run"
new_password=$(generated)
create_staff "$new_staff" "$new_password" operator
new_id=$created_staff
sign_in_staff "$new_staff" "$new_password" || fail "sign in of the new staff account was refused: $(cat "$work/staff-refusal")"
new_token=$(staff_token access_token)
new_refresh=$(staff_token refresh_token)
as "$new_token" request "member lookup by the new staff account" GET "$member_url" "$(hex 16)"
as_keycloak_admin expect "disabling the new staff account" 204 PUT "$keycloak/admin/realms/staff/users/$new_id" "$(hex 16)" '{"enabled":false}'
staff_sign_in_refused "$new_staff" "$new_password" "the disabled staff account was not refused"
[ "$(refresh_status "$new_refresh")" = 400 ] || fail "the disabled staff account refreshed its token: $(response)"
as "$new_token" call GET "$member_url" "$(hex 16)"
log "the access token of the disabled account still answers HTTP $http_status and expires in $(($(token_claim "$new_token" exp) - $(date +%s)))s"

log "five wrong passwords lock a staff account, and then even the right password is refused"
locked_staff="smoke-lock-$run"
locked_password=$(generated)
create_staff "$locked_staff" "$locked_password" viewer
locked_id=$created_staff
keycloak_admin_sign_in
for attempt in 1 2 3 4 5; do
  staff_sign_in_refused "$locked_staff" "Wrong-$(hex 8)-Pass-$attempt!" "a wrong password was not refused"
  eventually 30 "Keycloak did not count wrong password $attempt of $locked_staff" failures_counted "$locked_id" "$attempt"
  [ "$failures" = "$attempt" ] || fail "Keycloak counted $failures failures of $locked_staff after $attempt wrong passwords: $(response)"
  sleep 2
done
staff_sign_in_refused "$locked_staff" "$locked_password" "the right password was not refused on a locked account"
keycloak_admin_sign_in
as_keycloak_admin request "brute force status of $locked_staff" GET "$keycloak/admin/realms/staff/attack-detection/brute-force/users/$locked_id" "$(hex 16)"
[ "$(json_field disabled)" = True ] || fail "Keycloak does not report $locked_staff as locked: $(response)"
[ "$(json_field numFailures)" -ge 5 ] || fail "Keycloak counted fewer than five failures: $(response)"

log "the gateway has no route for what the admin console never asks for"
as_staff ADMIN expect "payment request through the admin console" 404 POST "$admin/api/payment/payment/request" "$(hex 16)" \
  '{"requestId":"smoke-admin-'$run'","requestMembershipId":"'$membership_id'","franchiseId":"'$merchant'","requestPrice":1}'
as_staff ADMIN expect "a path that climbs out of its segment" 307 GET "$member_url/..%2F..%2Fregister" "$(hex 16)"
as_staff ADMIN expect "the path it is redirected to" 404 GET "$admin/api/membership/register" "$(hex 16)"

log "a staff token means nothing to the customer site"
sign_in_default_staff ADMIN
as "$signed_in" expect "member lookup with a staff token on the web site" 401 GET "$web/api/membership/memberships/$membership_id" "$(hex 16)"
[ "$(json_field error)" = UNAUTHENTICATED ] || fail "member lookup with a staff token on the web site answered $(response)"

log "every service shipped its logs to ClickHouse"
for service in "${services[@]}"; do
  eventually 60 "no logs from $service in ClickHouse" service_logged_since_start "$service"
done

log "the components the services depend on shipped their logs too, and the Collector kept its own out"
for component in postgres keycloak kafka; do
  eventually 60 "no logs from $component in ClickHouse" component_logged "$component"
done
eventually 60 "no logs from vault in ClickHouse" component_logged vault
printed=$(clickhouse_query "SELECT count() FROM otel_logs WHERE match(Body, '^(Unseal Key|Root Token): ')")
[ "$printed" = 0 ] || fail "ClickHouse holds $printed lines with the unseal key or the root token that Vault prints at its start"
own=$(clickhouse_query "SELECT count() FROM otel_logs WHERE ServiceName = 'otel-collector'")
[ "$own" = 0 ] || fail "ClickHouse holds $own log lines of the Collector itself"

log "traces cross the service boundaries"
for check in \
  "HTTP:$payment_trace:payment-service,membership-service,money-service" \
  "Gate:$gate_trace:membership-service" \
  "Kafka:$kafka_trace:money-service,event-flow-service" \
  "payment flow:$payment_trace:payment-service,event-flow-service" \
  "remittance flow:$remittance_trace:remittance-service,event-flow-service" \
  "Saga:$saga_trace:wallet-service,money-service,banking-service"; do
  IFS=: read -r boundary trace required <<<"$check"
  eventually 60 "the $boundary trace does not span $required" trace_spans "$trace" "$required"
  log "$boundary trace $trace spans $required"
done

log "the trace of a saga top-up leads to the logs of its steps"
eventually 30 "no logs carry the saga trace id" trace_has_logs "$saga_trace"

log "the traces dashboard lists a request that one service answers alone, and no trace that a scheduler starts"
eventually 30 "the traces dashboard does not list the Gate trace" trace_listed "$gate_trace"
scheduled=$(clickhouse_query "SELECT countIf(TraceId IN ($(listed_traces))), count() FROM (SELECT DISTINCT TraceId FROM otel_traces WHERE Timestamp >= now() - INTERVAL 1 HOUR AND ParentSpanId = '' AND SpanKind != 'Server')")
read -r scheduled_listed scheduled <<<"$scheduled"
[ "$scheduled_listed" = 0 ] && [ "${scheduled:-0}" -gt 0 ] 2>/dev/null ||
  fail "the traces dashboard lists ${scheduled_listed:-?} of ${scheduled:-no} traces that a scheduler started"

log "anonymous Grafana visitors read dashboards but cannot change anything"
request "anonymous dashboard search" GET "$grafana/api/search" "$(hex 16)"
for write in \
  'api/dashboards/db {"dashboard":{"title":"smoke-'$run'","panels":[]},"overwrite":false}' \
  'api/folders {"title":"smoke-'$run'"}' \
  'api/datasources {"name":"smoke-'$run'","type":"prometheus","access":"proxy","url":"http://localhost"}' \
  'api/admin/users {"login":"smoke-'$run'","password":"Smoke-'$(hex 8)'"}'; do
  read -r path body <<<"$write"
  call POST "$grafana/$path" "$(hex 16)" "$body"
  case "$http_status" in
    401 | 403) ;;
    *) fail "anonymous POST /$path returned HTTP $http_status: $(response)" ;;
  esac
done

log "Grafana lists the alerts for requests that the gateway lets through uncounted, for stopped payouts and for a ledger that does not reconcile"
request "the alert rules of Prometheus in Grafana" GET "$grafana/api/prometheus/prometheus/api/v1/rules" "$(hex 16)"
for rule in GatewayRateLimitFailedOpen SettlementPayoutsStopped LedgerDoesNotReconcile LedgerEntryUnbalanced LedgerNotReconciled BankTransferNotConfirmed; do
  grafana_lists_rule "$rule" || fail "Grafana does not list the alert $rule of Prometheus: $(response)"
done

log "Prometheus sends its alerts to Alertmanager and Grafana reads Alertmanager"
request "the Alertmanagers of Prometheus" GET "$prometheus/api/v1/alertmanagers" "$(hex 16)"
python3 -c 'import json, sys; sys.exit(0 if any(":9093/" in a["url"] for a in json.load(open(sys.argv[1]))["data"]["activeAlertmanagers"]) else 1)' "$work/body" ||
  fail "Prometheus sends its alerts to no Alertmanager: $(response)"
request "the alerts of Alertmanager in Grafana" GET "$grafana/api/alertmanager/alertmanager/api/v2/status" "$(hex 16)"

log "the ClickHouse user behind Grafana reads the telemetry but cannot change it"
[ "$(as_grafana_reader "SELECT count() > 0 FROM otel_logs")" = 200 ] && [ "$(cat "$work/body")" = 1 ] ||
  fail "the grafana user could not read otel_logs: $(response)"
for statement in "CREATE TABLE otel.smoke_$run (id UInt8) ENGINE = Memory" "DROP TABLE otel.otel_logs" \
  "INSERT INTO otel.otel_logs (ServiceName) VALUES ('smoke')" "SELECT count() FROM system.users"; do
  [ "$(as_grafana_reader "$statement")" = 403 ] && grep -q '(ACCESS_DENIED)' "$work/body" || fail "the grafana user was not refused $statement: $(response)"
done

log "the Vault token of membership-service reads its key and nothing else"
[ "$(as_membership_vault GET kv-v1/data/encrypt/data/dbkey)" = 200 ] || fail "membership-service could not read its key: $(response)"
[ "$(as_membership_vault POST kv-v1/data/encrypt/data/dbkey '{"data":{"key":"smoke"}}')" = 403 ] || fail "membership-service could overwrite its key: $(response)"
[ "$(as_membership_vault GET sys/mounts)" = 403 ] || fail "membership-service could list the Vault mounts: $(response)"
[ "$(as_membership_vault POST auth/token/create '{}')" = 403 ] || fail "membership-service could create a Vault token: $(response)"

if [ "$stack" != kubernetes ]; then
  log "Vault holds the key again after it restarts"
  docker restart "$("${compose[@]}" ps -q vault)" >/dev/null || fail "could not restart the vault container"
  restored=no
  for _ in $(seq 1 30); do
    [ "$(as_membership_vault GET kv-v1/data/encrypt/data/dbkey)" = 200 ] && restored=yes && break
    sleep 2
  done
  [ "$restored" = yes ] || fail "membership-service could not read its key after Vault restarted: $(response)"

  log "the gateway serves each site from its new container within 10 seconds after the site containers are replaced"
  replace_site_containers
  eventually 10 "the gateway did not serve each site from its new container" sites_serve_their_own_pages
fi

log "no container runs as root and every port stays on the loopback address"
running_as_root=$(root_containers)
[ -z "$running_as_root" ] || fail "these containers run as root: $(echo $running_as_root)"
wide=$(wide_ports)
[ -z "$wide" ] || fail "these ports are reachable beyond the loopback address: $(echo $wide)"

sign_in_limit=$(sed -n 's/^    signIn: { requests: \([0-9]*\), unit: Minute }$/\1/p' "$root/deploy/charts/gateway/values.yaml")
[ -n "$sign_in_limit" ] || fail "deploy/charts/gateway/values.yaml has no signIn limit a minute"
limited_after=
sign_ups=$((sign_in_limit + 5))
failed_open_before=
if [ "$stack" = kubernetes ]; then
  sleep "$(python3 "$root/scripts/stack/rate_limit.py" wait 25)"
  failed_open_before=$(sign_ups_failed_open)
fi
for attempt in $(seq 1 "$sign_ups"); do
  call POST "$web/api/membership/memberships" "$(hex 16)" '{"name":"Smoke Limit","email":"smoke-limit-'$run'@example.com","address":"'$region'","corp":false}'
  case "$http_status" in
    400) ;;
    429) limited_after=$((attempt - 1)) && break ;;
    *) fail "sign up number $attempt without a password returned HTTP $http_status: $(response)" ;;
  esac
done
case "$stack" in
  kubernetes)
    log "the gateway answers 429 once one address signs up more than $sign_in_limit times a minute, and still serves the other requests"
    failed_open_after=$(sign_ups_failed_open)
    limit_held=$(python3 "$root/scripts/stack/rate_limit.py" verdict "$sign_in_limit" "$sign_ups" "$limited_after" "$failed_open_before" "$failed_open_after") ||
      fail "$limit_held"
    log "$limit_held"
    call POST "$web/api/membership/memberships?$(hex 4)" "$(hex 16)" '{"name":"Smoke Limit","email":"smoke-limit-'$run'@example.com","address":"'$region'","corp":false}'
    [ "$http_status" = 429 ] || fail "a sign-up with a query string returned HTTP $http_status while sign-up is limited: $(response)"
    as_member "$membership_id" request "member lookup while sign-up is limited" GET "$web/api/membership/memberships/$membership_id" "$(hex 16)"
    ;;
  *)
    log "the gateway of the Compose stack has no rate limit"
    [ -z "$limited_after" ] || fail "the gateway refused a sign-up after $limited_after, but Compose has no rate limit"
    ;;
esac

log "ClickHouse holds no secret of the stack"
for table in otel_logs otel_traces; do
  curl -sS --fail-with-body --max-time 300 -H @"$work/clickhouse-auth" --data-binary "SELECT * FROM $table FORMAT JSONEachRow" \
    --output "$work/$table.rows" "$clickhouse/?database=otel" || fail "ClickHouse did not return the rows of $table: $(head -c 300 "$work/$table.rows")"
  held=$(python3 "$root/scripts/stack/stored_secrets.py" "$env_file" "$table" <"$work/$table.rows") ||
    fail "ClickHouse holds a secret of infra/docker/.env, ${held:-and the check printed nothing}"
  ! grep -q -F "$api_key" "$work/$table.rows" || fail "ClickHouse holds the API key of the checkout in $table"
done

log "PASSED"
