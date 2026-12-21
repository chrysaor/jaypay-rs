#!/usr/bin/env bash
set -euo pipefail
set +x

if [[ -n ${DOCKER_HOST:-} && -n ${DOCKER_CONTEXT:-} ]]; then
  echo 'set only one of DOCKER_HOST and DOCKER_CONTEXT' >&2
  exit 1
fi
endpoint=${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}')}
unset DOCKER_CONTEXT
export DOCKER_HOST="$endpoint"
case "$endpoint" in
  unix://*) ;;
  *) echo "check-revgate needs a local Docker socket" >&2; exit 1 ;;
esac
test "$(revgate --version)" = 'revgate 0.7.0' || { echo 'check-revgate needs revgate 0.7.0' >&2; exit 1; }
image=$(awk '$1=="image:" && $2 ~ /^clickhouse\/clickhouse-server:/ {print $2; exit}' infra/docker/compose.yaml)
collector_image=$(awk '/^FROM otel\// {print $2}' infra/docker/otel-collector/Dockerfile)
for ref in "$image" "$collector_image"; do
  [[ $ref =~ @sha256:[a-f0-9]{64}$ ]] || { echo 'expected a pinned image' >&2; exit 1; }
  scripts/verify/pull-image.sh "$ref"
done

writer=$(openssl rand -hex 24)
reader=$(openssl rand -hex 24)
test -n "$reader" && test -n "$writer"
network="jaypay-revgate-$(openssl rand -hex 12)"
id="$network-store"
collector="$network-collector"
label="jaypay.rehearsal=$network"
cleanup() {
  local resource resources
  resources=$(docker ps -aq --no-trunc --filter "label=$label") || return 1
  for resource in $resources; do
    docker rm -f -v "$resource" >/dev/null || return 1
  done
  resources=$(docker network ls -q --no-trunc --filter "label=$label") || return 1
  for resource in $resources; do
    docker network rm "$resource" >/dev/null || return 1
  done
}
trap 'cleanup || { echo "check resources with label $label" >&2; exit 1; }' EXIT
trap 'exit 1' INT TERM
docker network create --label "$label" "$network" >/dev/null

CLICKHOUSE_PASSWORD="$writer" CLICKHOUSE_GRAFANA_PASSWORD="$reader" docker run -d --name "$id" --label "$label" --network "$network" --network-alias clickhouse \
  --user 101:101 --memory 1g --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs /tmp --tmpfs /var/lib/clickhouse:uid=101,gid=101 \
  -p 127.0.0.1::8123 -e CLICKHOUSE_SKIP_USER_SETUP=1 \
  -e CLICKHOUSE_PASSWORD -e CLICKHOUSE_GRAFANA_PASSWORD \
  -v "$PWD/infra/docker/clickhouse/config.d/jaypay.xml:/etc/clickhouse-server/config.d/jaypay.xml:ro" \
  -v "$PWD/infra/docker/clickhouse/users.d/jaypay.xml:/etc/clickhouse-server/users.d/jaypay.xml:ro" "$image" >/dev/null

local_port() {
  local address
  address=$(docker port "$1" "$2/tcp")
  [[ $address =~ ^127\.0\.0\.1:[0-9]+$ ]] || return 1
  echo "http://$address"
}
url=$(local_port "$id" 8123)
for attempt in {1..30}; do
  if curl -q --noproxy '*' -fs --max-time 2 "$url/ping" >/dev/null; then break; fi
  if test "$attempt" -eq 30; then echo "ClickHouse did not start" >&2; exit 1; fi
  sleep 1
done
CLICKHOUSE_PASSWORD="$writer" docker run -d --name "$collector" --label "$label" --network "$network" \
  --memory 256m --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs /var/lib/otelcol:mode=1777 -p 127.0.0.1::4318 \
  -e CLICKHOUSE_PASSWORD -v "$PWD/infra/docker/otel-collector/config.yaml:/etc/otelcol-contrib/config.yaml:ro" \
  "$collector_image" --config=/etc/otelcol-contrib/config.yaml >/dev/null
ingest="$(local_port "$collector" 4318)/v1/traces"
for attempt in {1..30}; do
  if curl -q --noproxy '*' -s -o /dev/null --max-time 2 "$ingest"; then break; fi
  if test "$attempt" -eq 30; then echo "Collector did not start" >&2; exit 1; fi
  sleep 1
done
python3 - "$ingest" <<'PY'
import json, sys, time, urllib.request

def attributes(values):
    return [{"key": key, "value": {"stringValue": value}} for key, value in values.items()]

now = time.time_ns()
groups = []
for side, revision in enumerate(("64b8d95f77", "75bc9649b6")):
    resource = attributes({"service.name": "payment-service", "k8s.namespace.name": "dev",
                           "k8s.deployment.name": "payment-service", "k8s.pod.label.pod-template-hash": revision})
    spans = []
    for case, errors in enumerate(((0, 0), (0, 3), (0, 0), (4, 4), (4, 0), (0, 2), (2, 3))):
        for i in range(199 if case == 2 and side else 200):
            n = 1 + case * 400 + side * 200 + i
            failed = i < errors[side]
            fields = attributes({"revgate.run_id": f"case-{case}"})
            fields.append({"key": "http.response.status_code", "value": {"intValue": "500" if failed else "200"}})
            spans.append({"traceId": f"{n:032x}", "spanId": f"{n:016x}", "kind": 2,
                          "name": "GET /example", "attributes": fields,
                          "startTimeUnixNano": str(now - 1000000), "endTimeUnixNano": str(now)})
    groups.append({"resource": {"attributes": resource}, "scopeSpans": [{"spans": spans}]})
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
request = urllib.request.Request(sys.argv[1], json.dumps({"resourceSpans": groups}).encode(),
                                 {"Content-Type": "application/json"})
with opener.open(request, timeout=10) as response:
    if int(json.load(response).get("partialSuccess", {}).get("rejectedSpans", 0)):
        raise SystemExit("collector rejected spans")
PY

check_case() {
  result=0
  report=$(REVGATE_CLICKHOUSE_PASSWORD="$reader" REVGATE_CLICKHOUSE_USER=grafana revgate compare --store clickhouse --clickhouse-url "$url" \
      --namespace dev --deployment payment-service --route 'GET /example' \
      --run-id "case-$1" --baseline 64b8d95f77 --candidate 75bc9649b6 \
      --expected-per-revision 200 --max-delta-pp 1 --max-5xx-pct 1 --ceiling-scope both \
      --timeout 10s --output json "${@:7}") || result=$?
  if test "$result" -ne "$2"; then
    echo "case $1 returned $result, expected $2" >&2
    exit 1
  fi
  python3 - "$1" "$3" "$4" "$5" "$6" "${7:-}" <<'PY' 3<<<"$report"
import json
import sys

case, status, baseline_errors, candidate_count, candidate_errors, mode = sys.argv[1:]
with open(3) as source:
    report = json.load(source)
expected = [(200, int(baseline_errors)), (int(candidate_count), int(candidate_errors))]
actual = [(report[key]["observed"], report[key]["http_5xx"]) for key in ("baseline", "candidate")]
if report["status"] != status or actual != expected:
    raise SystemExit(f"case {case}: unexpected verdict or counts")
policy = report["policy"]
relative = {"1": "regression", "2": "inconclusive"}.get(case, "pass")
if policy["relative"] != relative:
    raise SystemExit(f"case {case}: unexpected relative assessment")
baseline = "unhealthy_baseline" if int(baseline_errors) > 2 else "within_ceiling"
candidate = "above_ceiling" if int(candidate_errors) > 2 else "within_ceiling"
if int(candidate_count) < 200:
    candidate = "insufficient"
if policy["baseline"] != baseline or policy["candidate"] != candidate:
    raise SystemExit(f"case {case}: unexpected ceiling assessment")
if mode == "--strict" and policy["confidence"]["reason"] != "unresolved":
    raise SystemExit("the small sample must not establish confidence")
label = " (strict)" if mode else ""
print(f"case {case}{label}: {status}, (requests, 5xx) {actual}")
PY
}
check_case 0 0 pass 0 200 0
check_case 1 1 regression 0 200 3
check_case 2 3 inconclusive 0 199 0
check_case 3 1 regression 4 200 4
check_case 4 3 inconclusive 4 200 0
check_case 5 0 pass 0 200 2
check_case 6 1 regression 2 200 3
check_case 0 3 inconclusive 0 200 0 --strict
CLICKHOUSE_PASSWORD="$writer" REVGATE_CLICKHOUSE_PASSWORD="$reader" python3 scripts/verify/revgate_snapshots.py "$url"
unset writer reader
echo 'Synthetic comparison only. No rollout is approved.'
