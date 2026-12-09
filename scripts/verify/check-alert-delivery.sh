#!/usr/bin/env bash
set -uo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
config_dir=$root/infra/docker/alertmanager
image=$(sed -n 's/^ *image: *\(prom\/alertmanager:.*\)$/\1/p' "$root/infra/docker/compose.yaml")
[ -n "$image" ] || { echo "check-alert-delivery: infra/docker/compose.yaml runs no prom/alertmanager image" >&2; exit 1; }
[ -f "$config_dir/start.sh" ] || { echo "check-alert-delivery: infra/docker/alertmanager/start.sh is missing" >&2; exit 1; }
"$root/scripts/verify/pull-image.sh" "$image" || exit 1

random() { od -An -N8 -tx1 /dev/urandom | tr -d ' \n'; }
run=jaypay-alert-delivery-$(random)
work=$root/build/$run
grafana=http://localhost:3030
failures=0
mkdir -p "$work/www/cgi-bin" "$work/captured" || exit 1

cleanup() {
  docker rm -f "$run-alertmanager" "$run-capture" >/dev/null 2>&1
  docker network rm "$run" >/dev/null 2>&1
  rm -rf "$work"
}
trap cleanup EXIT

fail() {
  echo "check-alert-delivery: $*" >&2
  failures=$((failures + 1))
}

address() {
  printf 'http://%s-capture:8080/cgi-bin/%s/%s' "$run" "$1" "$(random)"
}

alertmanager() {
  local slack=$1 discord=$2
  shift 2
  docker run --rm --user 65534:65534 --read-only --tmpfs /tmp --network none \
    -e GRAFANA_URL="$grafana" -e ALERT_SLACK_WEBHOOK_URL="$slack" -e ALERT_DISCORD_WEBHOOK_URL="$discord" \
    -v "$config_dir:/etc/alertmanager:ro" --entrypoint /bin/sh "$image" /etc/alertmanager/start.sh "$@"
}

configuration() {
  alertmanager "$1" "$2" sh -c 'amtool check-config /tmp/alertmanager/alertmanager.yml >/tmp/check 2>&1 || { cat /tmp/check >&2; exit 1; }
    cat /tmp/alertmanager/alertmanager.yml' 2>"$work/errors" || { cat "$work/errors" >&2; return 1; }
}

expect_configs() {
  local name=$1 config=$2 slack=$3 discord=$4 key want found
  for key in slack_configs discord_configs; do
    want=$slack
    [ "$key" = discord_configs ] && want=$discord
    found=no
    grep -q "^    $key:$" <<<"$config" && found=yes
    [ "$found" = "$want" ] || fail "$name: the configuration has $key $found, expected $want"
  done
}

for combination in "none no no" "slack yes no" "discord no yes" "both yes yes"; do
  read -r name slack discord <<<"$combination"
  slack_url=
  discord_url=
  [ "$slack" = yes ] && slack_url=$(address slack)
  [ "$discord" = yes ] && discord_url=$(address discord)
  config=$(configuration "$slack_url" "$discord_url") || { fail "$name: start.sh wrote a configuration amtool refuses"; continue; }
  expect_configs "$name" "$config" "$slack" "$discord"
  for url in "$slack_url" "$discord_url"; do
    [ -z "$url" ] || ! grep -qF "$url" <<<"$config" || fail "$name: the configuration holds a webhook address instead of the file that holds it"
  done
done

routes=$(alertmanager "$(address slack)" "$(address discord)" sh -c '
  for labels in "severity=critical alertname=LedgerDoesNotReconcile" "severity=warning alertname=OutboxMessageWaits" "alertname=Unlabelled"; do
    amtool config routes test --config.file=/tmp/alertmanager/alertmanager.yml $labels
  done')
[ "$routes" = "$(printf 'critical\nwarning\nwarning')" ] ||
  fail "a critical alert goes to critical and every other alert to warning, the routes answered: $(tr '\n' ' ' <<<"$routes")"

for channel in slack discord; do
  printf '#!/bin/sh\nhead -c "${CONTENT_LENGTH:-0}" >"/captured/%s-$$.json"\nprintf "Content-Type: text/plain\\r\\n\\r\\nok"\n' "$channel" \
    >"$work/www/cgi-bin/$channel"
  chmod 755 "$work/www/cgi-bin/$channel"
done
docker network create "$run" >/dev/null || exit 1
docker run -d --name "$run-capture" --network "$run" --user "$(id -u):$(id -g)" --read-only \
  -v "$work/www:/www:ro" -v "$work/captured:/captured" --entrypoint httpd "$image" -f -p 8080 -h /www >/dev/null || exit 1
docker run -d --name "$run-alertmanager" --network "$run" --user 65534:65534 --read-only --tmpfs /tmp \
  -e GRAFANA_URL="$grafana" -e ALERT_SLACK_WEBHOOK_URL="$(address slack)" -e ALERT_DISCORD_WEBHOOK_URL="$(address discord)" \
  -v "$config_dir:/etc/alertmanager:ro" --entrypoint /bin/sh "$image" /etc/alertmanager/start.sh \
  /bin/alertmanager --config.file=/tmp/alertmanager/alertmanager.yml --storage.path=/tmp/data --cluster.listen-address= >/dev/null || exit 1

amtool() {
  docker run --rm --network "$run" --entrypoint amtool "$image" --alertmanager.url="http://$run-alertmanager:9093" "$@"
}
for attempt in $(seq 30); do
  amtool config show >/dev/null 2>&1 && break
  [ "$attempt" -lt 30 ] || { docker logs "$run-alertmanager" >&2; fail "Alertmanager did not start"; exit 1; }
  sleep 1
done

ledger_summary="The ledger that money-service reconciled does not match the wallets $(random)"
outbox_summary="A message of money-service has waited 6m in outlast_outbox $(random)"
amtool alert add alertname=LedgerDoesNotReconcile severity=critical service=money-service "--annotation=summary=$ledger_summary" >/dev/null &&
  amtool alert add alertname=ServiceDown severity=critical service=remittance-service "--annotation=summary=Prometheus has not reached remittance-service" >/dev/null &&
  amtool alert add alertname=RemittanceSweepGaveUp severity=warning service=remittance-service "--annotation=summary=2 remittances are unfinished" >/dev/null &&
  amtool alert add alertname=OutboxMessageWaits severity=warning service=money-service "--annotation=summary=$outbox_summary" >/dev/null ||
  { fail "amtool could not add the alerts"; exit 1; }

captured() {
  grep -lF "$2" "$work/captured/$1"-*.json 2>/dev/null | head -n 1
}
for attempt in $(seq 90); do
  [ -n "$(captured slack OutboxMessageWaits)" ] && [ -n "$(captured discord OutboxMessageWaits)" ] && break
  [ "$attempt" -lt 90 ] || { docker logs "$run-alertmanager" >&2; fail "no warning reached the webhooks within 90 seconds"; }
  sleep 1
done

for channel in slack discord; do
  critical=$(captured "$channel" LedgerDoesNotReconcile)
  warning=$(captured "$channel" OutboxMessageWaits)
  if [ -z "$critical" ]; then
    fail "$channel: LedgerDoesNotReconcile was not delivered"
  else
    mention="@here"
    [ "$channel" = slack ] && mention='\u003c!here\u003e'
    for text in "$ledger_summary" "money-service" "severity=critical" "$grafana/d/jaypay-flows" "$mention" "FIRING"; do
      grep -qF "$text" "$critical" || fail "$channel: the message of LedgerDoesNotReconcile does not hold $text: $(cat "$critical")"
    done
  fi
  if [ -z "$warning" ]; then
    fail "$channel: OutboxMessageWaits was not delivered"
  else
    grep -qF "$outbox_summary" "$warning" || fail "$channel: the message of OutboxMessageWaits does not hold its summary: $(cat "$warning")"
    ! grep -qE '@here|!here' "$warning" || fail "$channel: a warning mentions everyone: $(cat "$warning")"
  fi
  [ -n "$(captured "$channel" ServiceDown)" ] || fail "$channel: ServiceDown was not delivered"
  [ -z "$(captured "$channel" RemittanceSweepGaveUp)" ] || fail "$channel: RemittanceSweepGaveUp was delivered although ServiceDown of its service fires"
done

[ "$failures" -eq 0 ] || { echo "check-alert-delivery: $failures problem(s)" >&2; exit 1; }
echo "check-alert-delivery: the configuration routes, inhibits and delivers to Slack and Discord, and leaves out a channel without its address"
