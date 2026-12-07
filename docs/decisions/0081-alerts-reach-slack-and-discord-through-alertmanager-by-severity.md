# 0081. Alerts reach Slack and Discord through Alertmanager, by severity

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Prometheus evaluates the alert rules of `infra/docker/prometheus/alerts.yml`, and Prometheus and Grafana show them, but nothing sent an alert to anybody. [#27](https://github.com/chrysaor/jaypay-rs/issues/27) asks for counters of how each flow ends, by refusal reason and by failure, a dashboard kept in the repository, and alerts for the states that need an operator and for a refusal rate that leaves its usual range. It leaves open where alerts are sent and says a new component needs the owner's approval. [#28](https://github.com/chrysaor/jaypay-rs/issues/28) asks to send the alerts to Slack and Discord with a policy that groups and repeats them, with the webhook addresses only in the environment or a Secret, and a stack that starts and sends nothing without them. The owner asked for the delivery by severity through Alertmanager or the like, with grouping, a repeat interval, resolved messages and inhibition of the alerts of a service that is down.

## Options

- A contact point and a notification policy of Grafana. Grafana sends only the alerts it evaluates itself, so the rules would move from Prometheus to Grafana and lose their `promtool` tests in `alerts.test.yml`.
- Alertmanager next to Prometheus. One more component, which delivers the rules as they are and has Slack and Discord receivers, routes, inhibition and `amtool` to test them. This was chosen.

## Decision

- Every alert carries `severity`, `critical` or `warning`, and the ones whose expression has no service carry a fixed `service`. `critical` is money that moved wrongly, may move wrongly, or stopped moving; `warning` is work that waits for a person or a part of the stack that is impaired. [docs/alerts.md](../alerts.md) gives each alert its severity, its meaning and what to do.
- `FlowEvents` counts every flow step in `jaypay_flow_steps_total{flow_type, step, outcome, reason}` before it goes to Kafka. Recording rules sort the steps that end a flow into finished, refused before money moved, and failed after the flow was accepted, and give the share of each over 30 minutes and a day. `FlowRefusalRateAboveUsual` fires on a refusal share over 10% and twice the share of the last day, `FlowFailureRateHigh` on a failure share over 5%, both over at least 20 flows in 30 minutes, and `FlowsNotFinishing` on 10 endings without one finished. `ServiceDown` fires when Prometheus has not reached a service for 2 minutes.
- The dashboard JayPay flows, `infra/docker/grafana/dashboards/flows.json`, shows the endings, the reasons, the work that waits for a person, and the reconciliation, by environment.
- Alertmanager `v0.35.1` runs in Compose and as the release `alertmanager` of the dependency chart. Prometheus sends it every alert. Critical alerts are sent after 10 seconds and repeated every hour with `@here`, warnings after 30 seconds and every 12 hours. Alerts are grouped by alert name, environment and service, and resolved ones are sent. `ServiceDown` holds back the other alerts of its service, `SettlementPayoutsStopped` holds back `PaidPaymentNotPaidOut`, and `FlowsNotFinishing` holds back the rate alerts of its flow. Both channels receive both severities.
- The addresses come from `ALERT_SLACK_WEBHOOK_URL` and `ALERT_DISCORD_WEBHOOK_URL` only, in `infra/docker/.env` or as optional keys of the Secret. `start.sh` writes each into a file that Alertmanager reads through `api_url_file` and `webhook_url_file`, and leaves a channel without its address out of the configuration.
- `scripts/check-alert-delivery.sh`, in `make verify STEPS=charts`, checks every combination of addresses, the routes, the messages and the inhibition against a local server instead of Slack and Discord.

## What we gave up

- One more container, 128 MiB, and one more network call, from Prometheus and Grafana to Alertmanager.
- The thresholds are a first guess. [#27](https://github.com/chrysaor/jaypay-rs/issues/27) asks for them once the load test shows the usual range.
- One instance of Alertmanager. While it is down, no alert reaches anybody, and nothing outside the stack notices it.
- Both channels get every alert. Separate channels for critical and warning need a second pair of addresses.
- A step that ends a flow is counted by the service that reached it, so a flow whose last step was never published is counted in no ending.

## When to decide again

- When the load test of [#159](https://github.com/chrysaor/jaypay-rs/issues/159) shows the usual range of each flow.
- When an on-call service such as PagerDuty or Opsgenie takes the critical alerts, or the stack runs Alertmanager in more than one instance.

## Links

- [#27](https://github.com/chrysaor/jaypay-rs/issues/27)
- [#28](https://github.com/chrysaor/jaypay-rs/issues/28)
