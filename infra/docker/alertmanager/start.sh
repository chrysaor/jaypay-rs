#!/bin/sh
set -eu

generated=/tmp/alertmanager
umask 077
mkdir -p "$generated"

left_out=" "
missing=""
keep() {
  file=$1 address=$2 configs=$3
  if [ -n "$address" ]; then
    printf '%s' "$address" >"$generated/$file"
  else
    rm -f "$generated/$file"
    left_out="$left_out$configs: "
    missing="$missing ${configs%_configs}"
  fi
}
keep slack-webhook-url "${ALERT_SLACK_WEBHOOK_URL:-}" slack_configs
keep discord-webhook-url "${ALERT_DISCORD_WEBHOOK_URL:-}" discord_configs

printf '{{ define "jaypay.grafana" }}%s{{ end }}\n' "${GRAFANA_URL:?GRAFANA_URL names the Grafana the notifications link to}" >"$generated/grafana.tmpl"

awk -v left_out="$left_out" '
  /^[^ ]/ || /^  - / || /^    [a-z_]+:/ { skipping = 0 }
  /^    [a-z_]+_configs:$/ { skipping = index(left_out, " " $1 " ") > 0 }
  !skipping
' /etc/alertmanager/alertmanager.yml >"$generated/alertmanager.yml"

[ -z "$missing" ] || echo "start.sh: no webhook address for$missing, so no notification goes there" >&2

exec "$@"
