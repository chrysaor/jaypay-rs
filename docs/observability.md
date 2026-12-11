# Observability

What the services write as logs, traces and metrics, how the stack collects them, and how to change a log level. [alerts.md](alerts.md) lists the alerts and what to do about each.

## Logs, traces and metrics of a service

The service writes one JSON line per log event to stdout, with `timestamp`, `level`, `target`, `message`, the `fields` of the event, and the `trace_id` and `span_id` of the request it belongs to. It sends its spans over OTLP HTTP to the Collector and carries the trace to membership-service and money-service in the `traceparent` header. It sends no logs over OTLP. The Collector reads the lines from the container log file, see [The Collector reads the stdout of a Rust service](#the-collector-reads-the-stdout-of-a-rust-service), and writes them to `otel.otel_logs`, where the Grafana dashboards of logs and traces show them as they show the logs of a Java service.

### The Collector reads the stdout of a Rust service

`infra/docker/otel-collector/config.yaml` has a `file_log` receiver next to the `otlp` one, and both feed the logs pipeline that writes to ClickHouse. Of each JSON line it takes `timestamp` as the time of the record, `level` as `SeverityText` and its severity number, `trace_id` and `span_id` as `TraceId` and `SpanId`, `target` as `ScopeName`, which the dashboards show as the logger, `message` as `Body`, and each of the `fields` as an attribute. A line that is not JSON, such as a panic message on stderr, is stored with the whole line as `Body` and the time the container runtime wrote it. The resource carries `service.name` and `deployment.environment.name`, so the same queries find a Rust service and a Java service by `ServiceName` and the Environment variable.

The receiver `file_log` reads the services that `infra/docker/service-images.yaml` names. A second receiver, `file_log/components`, reads every other container, see [The Collector reads the other containers too](#the-collector-reads-the-other-containers-too).

| | Compose | Cluster |
| --- | --- | --- |
| Files | every `/var/lib/docker/containers/*/*-json.log`, mounted read-only | `/var/log/pods/*/<service>/*.log` of each service, rendered from `service-images.yaml` |
| Which lines are kept | lines whose container has the label `jaypay.logs=stdout`, which `backend/Dockerfile` sets on every Rust image and the `labels` option of the `json-file` driver writes into each line | every line of the files above |
| `service.name` | the label `com.docker.compose.service` | the container name |
| `deployment.environment.name` | `compose` | the namespace |
| The Collector runs as | `0:0` with no capability, a read-only root file system and `no-new-privileges`, because only root can list `/var/lib/docker/containers` | `10001:10001` with the supplemental group `0`, a DaemonSet with one pod on each node |

In Compose the Collector reads the log file of every container on the Docker host and drops the lines without the label, the containers of other projects included. In the cluster `file_log` opens only the files of the services. A new service gets an entry in `service-images.yaml`: the image brings the label in Compose, and the chart adds its pod logs in the cluster. The receiver keeps its place in each file in `/var/lib/otelcol`, the named volume `otel-collector-state` in Compose and an emptyDir in the cluster, so a Collector that restarts goes on where it stopped, in Compose also after `docker compose down` and `up`. A new pod in the cluster reads the files from their start again and stores the lines that are still there a second time, see decision [0024](decisions/archive/0001-0050/0024-the-collector-keeps-its-place-in-a-volume-in-compose.md). `make verify STEPS=charts` runs the Collector image of `infra/docker/otel-collector/Dockerfile` on log files in both formats, the Docker `json-file` format and the CRI format, with the configuration of Compose and the rendered one of the cluster, and fails when a record misses a field or a line of a container without the label is stored.

### The Collector reads the other containers too

The receiver `file_log/components` collects the logs of everything else the stack runs: PostgreSQL, Kafka, Keycloak, Vault, ClickHouse, Prometheus, Grafana, the gateway, the frontend sites and the jobs that run once. It parses nothing. Each line is stored as it was written, JSON or not, with the time the container runtime gave it, no level and no trace id. Its resource carries `service.name`, `deployment.environment.name` and `jaypay.logs=component`, which tells it from a service line. One thing is dropped: the two lines with the unseal key and the root token that Vault in dev mode prints at its start. Whatever else a component prints is stored, a secret too. `make smoke` and `make k8s-smoke` read every stored log line and span at their end and fail when one holds a value of `infra/docker/.env` whose key is not a user name, so a secret of the stack that reaches the store is found there. A secret that is not in that file is not.

| | Compose | Cluster |
| --- | --- | --- |
| Which containers | those with the label `jaypay.logs=component`, which `compose.yaml` sets on every container but the Collector and the services | every container on the node but the services, the Collector and what `skippedLogs` of `deploy/envs/platform/dependency/otel-collector.yaml` names as `<namespace>/<container>`: Argo CD, the Envoy Gateway controller, `kube-system` and the storage provisioner. `kubectl logs` reads those |
| `service.name` | the label `com.docker.compose.service` | the container name, so an init container has its own name |
| `deployment.environment.name` | `compose` | the namespace, such as `platform` or `local`, and `envoy-gateway-system` for the proxies of the gateway |

The Collector does not collect its own log. A line about a failed export would otherwise be exported again.

The dashboard **JayPay logs** has the variable Containers, which shows the services, the dependencies or both, and starts with the services. `make verify` runs both receivers against log files of each kind, and the smoke test checks that PostgreSQL, Keycloak and Kafka have lines in ClickHouse and that the Collector has none.

The management port serves `http_server_requests_seconds` and `http_client_requests_seconds` with the labels `method`, `uri`, `status` and `outcome`, so the panels of the dashboard Service overview that read them show this service. The pool and Kafka panels show nothing for it.

## Log levels

Every service logs at `INFO` in local, dev and prod alike, decision [0033](decisions/archive/0001-0050/0033-every-environment-logs-at-info.md), and its levels follow the rule in [CONTRIBUTING.md](../CONTRIBUTING.md#logging). A service reads its levels from `RUST_LOG`, a list of `target=level` with a bare level for every other target, so `RUST_LOG=money_service=debug,info` turns on the `DEBUG` lines of money-service without a new image. The level decides which lines are written and nothing else: at `RUST_LOG=warn` a service still sends the spans of its requests.

With Compose, write the variable into a second file for one service and recreate only that container. `build/` is ignored by git:

```sh
printf 'services:\n  money-service:\n    environment:\n      RUST_LOG: money_service=debug,info\n' > build/log-level.yaml
docker compose -f infra/docker/compose.yaml -f build/log-level.yaml up -d --no-deps money-service
```

`cd infra/docker && docker compose up -d --no-deps money-service` puts the default back.

On Kubernetes, add the variable to `env` in `deploy/envs/<env>/service/<service>.yaml`. Argo CD syncs the change and replaces the pod. `kubectl set env` does not last, because Argo CD heals what differs from Git. In `deploy/envs/local` the gate requires the same environment as `compose.yaml`, so for the local cluster add the same line to the service's `environment` in `infra/docker/compose.yaml`, run `make k8s-up`, and remove both lines afterwards.

## Alerts

Prometheus scrapes `/metrics` on the management port 9080 of every service, evaluates the rules of `infra/docker/prometheus/alerts.yml` and sends each firing alert to Alertmanager on `alertmanager:9093`. Alertmanager groups the alerts, holds back the ones that another alert explains, and posts them to the Slack and Discord webhooks in `ALERT_SLACK_WEBHOOK_URL` and `ALERT_DISCORD_WEBHOOK_URL`, critical ones every hour and warnings every 12 hours until they resolve. Grafana reads Prometheus and Alertmanager. No service calls Alertmanager or the webhooks itself. [alerts.md](alerts.md) lists every alert with its severity, its meaning and what to do.

## Metrics of money-service

- At start and every `RECONCILE_EVERY`, 60 seconds, money-service reconciles the ledger the same way and keeps the answer for Prometheus. The gauges `jaypay_ledger_difference`, `jaypay_ledger_mismatched_wallets`, `jaypay_ledger_mismatched_account_balances` and `jaypay_ledger_unbalanced_entries` carry the numbers of the last reconciliation that succeeded, `jaypay_ledger_clearing_oldest_item_age_seconds` the age of the oldest open item of each clearing account, labelled `account`, or 0 when none is open, and `jaypay_ledger_reconciled_timestamp_seconds` when it succeeded. None of them exists before the first reconciliation that succeeds, and a reconciliation that fails changes none of them. In `infra/docker/prometheus/alerts.yml`, `LedgerDoesNotReconcile` fires while the difference or the count of mismatched wallets is not 0, `LedgerEntryUnbalanced` while an entry does not balance, and `LedgerNotReconciled` once no money-service has reconciled the ledger for 5 minutes, or for 3 minutes no money-service reports a reconciliation at all. `BankTransferNotConfirmed` fires while the oldest item in `BANK_TRANSFER_CLEARING` is older than an hour, a payout or a bank transfer the bank has not confirmed. A balance in a clearing account, and any item in `DIRECT_TOP_UP_CLEARING`, raise no alert. Decision [0058](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0058-ledger-reconciled-on-a-schedule-for-its-alerts.md).
- At start and every `WATCH_EVERY`, 30 seconds, money-service reads what the automatic recovery gave up or cannot finish and keeps it for Prometheus: `jaypay_recharge_rollbacks_unconfirmed`, the top-ups stored as `ROLLBACK_UNCONFIRMED`, `jaypay_recharges_needing_review`, those of them the saga stopped asking the bank about, `jaypay_outbox_messages` and `jaypay_outbox_oldest_message_age_seconds`, the messages in `outlast_outbox` and the time since the oldest was published, which a retry does not reset, `jaypay_wallet_recharged_set_aside`, the `wallet-recharged` messages a person set aside and did not send again, `jaypay_recharge_notice_events_behind`, `jaypay_recharge_notice_oldest_event_age_seconds` and `jaypay_recharge_notice_parts_stopped`, the wallet events the part of the recharge notices that is furthest behind has not read, the age of the oldest of them and the parts whose last read failed, `jaypay_deadlines_failed`, the deadlines that are marked failed, and `jaypay_deadline_oldest_overdue_seconds`, the time since the oldest deadline that can still run was first due, which a retry does not reset. An age is 0 when nothing waits. None of them exists before the first read that succeeds, and a read that fails logs a `WARN` and changes none. In `alerts.yml`, `RechargeRollbackUnconfirmed` fires while a top-up is `ROLLBACK_UNCONFIRMED`, `OutboxMessageWaits`, `RechargeNoticesWait` and `DeadlineOverdue` while the age is over 5 minutes, `RechargeNoticesStopped` while a part failed its reads for 5 minutes, and `DeadlineFailed` while a deadline is failed. The deadline worker tries a deadline `RECHARGE_DEADLINE_ATTEMPTS` times, 10: a deadline that fails runs again after 1 second, doubling up to `SWEEP_EVERY`, 30 seconds, and after the tenth failure, about 2 and a half minutes later, it is marked failed, `DeadlineFailed` fires and its top-up is on the review list. A deadline that is still retried raises `DeadlineOverdue`, 5 minutes after it was first due. See decision [0061](decisions/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md). `FlowStepsDropped` fires for 10 minutes after a service dropped a flow step.
- money-service runs nine workers in the background of each instance: the four dispatchers of the saga steps, `recharge-steps`, the dispatcher that sends credited top-ups to Kafka, `wallet-recharges`, the deadline worker, `recharge-deadlines`, and the rounds above and the hourly delete, `reconcile`, `watch-what-gave-up` and `forget-ended-recharges`. None of them ends with a panic, see decision [0059](decisions/0059-a-worker-outlives-a-panic-and-counts-it.md). A call of a step, a send to Kafka or a deadline that panics is retried like one that failed: its row gets its lease back at once, the attempt counts, the delay grows and `last_error` begins with `panicked: `, while the worker goes on with the other rows. A panic anywhere else in a worker, and a worker that returns, starts the worker again after `RESTART_AFTER`, 5 seconds, with an `ERROR` that names it. `jaypay_worker_panics_total`, labelled `worker` with the names above, counts the panics each outlived since the process started and is 0 from the start, and `WorkerPanicked` in `alerts.yml` fires for 10 minutes after a panic. The count is kept in the process, so it starts again at 0 when the process restarts.
- The other services start their background rounds the same way, through `Workers` in `backend/libs/common/src/workers.rs`, which money-service uses too: payment-service runs `sweep`, `settle` and `reconcile-merchants`, remittance-service `sweep`, money-query-service `forget-handled-recharges` and event-flow-service `forget-ended-flows`. A round that panics or returns starts again after `RESTART_AFTER`, and `jaypay_worker_panics_total` of that service counts its panics under its name. The exceptions are in [limitations.md](limitations.md), under Background tasks.

## Metrics of remittance-service

The service logs, traces and serves `http_server_requests_seconds` and `http_client_requests_seconds` the way money-aggregation-service does. It also serves `db_pool_connections_active`, `db_pool_connections_idle`, `db_pool_connections_pending` and `db_pool_connections_max` for its pool, so the pool panels of the dashboard Service overview show it. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

## Metrics of payment-service

The service logs, traces and serves `http_server_requests_seconds`, `http_client_requests_seconds` and the `db_pool_connections_*` gauges the way remittance-service does, and `jaypay_settlement_payouts_stopped` as above. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

## Steps of the flows

### What event-flow-service counts

money-service publishes every top-up step, remittance-service every remittance step and payment-service every payment and settlement step. A step whose call got no answer publishes nothing until the retry gets one.

Before a step goes to Kafka, `FlowEvents` counts it in `jaypay_flow_steps_total{flow_type, step, outcome, reason}` of the service that reached it, so the count holds when Kafka does not take the step. The reason is the fixed sentence of the step and never an id or an amount. The recording rules of the group `flows` in `infra/docker/prometheus/alerts.yml` sort the steps that end a flow into `jaypay:flow_endings_total{ending}`:

| Ending | Steps |
| --- | --- |
| `finished` | succeeded `WALLET_INCREASED`, `RECEIVER_CREDITED`, `BANK_TRANSFERRED`, `PAYER_DEBITED` and `PAYMENT_SETTLED` |
| `refused` | failed `RECHARGE_REQUESTED`, `REMITTANCE_REQUESTED`, `SENDER_DEBITED`, `PAYMENT_REQUESTED` and `PAYER_DEBITED`, and `RECHARGE_FAILED` for any reason but its deadline: the flow ended before money moved |
| `failed` | failed `RECEIVER_CREDITED`, `BANK_TRANSFERRED` and `MERCHANT_PAID_OUT`, and `RECHARGE_FAILED` because of its deadline: the flow ended after it was accepted |

The rules give the share of each ending over 30 minutes and over a day, which the dashboard JayPay flows shows with the reasons, and the alerts `FlowRefusalRateAboveUsual`, `FlowFailureRateHigh` and `FlowsNotFinishing` of [docs/alerts.md](alerts.md) watch.

#### The series of jaypay_flow_steps_total

Each label of `jaypay_flow_steps_total` is a fixed string in the code, never an id, an amount or a text from a request, so the series are the combinations that the flow adapters `backend/services/<service>/src/adapter/flow.rs` publish: at most 65 series in each environment, 23 from money-service, 12 from remittance-service and 30 from payment-service. A service that runs more than one replica multiplies its share by its replicas, because Prometheus scrapes each through its Service and keeps one `instance`. `scripts/verify/check-docs.py` reads the step names and reasons of those adapters, of `RechargeFailure` in money-service and of `RefundRefusal` in payment-service and fails when this table misses one or lists one the code no longer publishes, and when the number above differs from its rows. The reason is `""` where the table says none.

| Flow | Step | Outcome | Reason |
| --- | --- | --- | --- |
| `RECHARGE` | `RECHARGE_REQUESTED` | `SUCCEEDED` | none |
| `RECHARGE` | `RECHARGE_REQUESTED` | `FAILED` | The member has no registered bank account |
| `RECHARGE` | `RECHARGE_REQUESTED` | `FAILED` | membership-service did not confirm the member |
| `RECHARGE` | `RECHARGE_REQUESTED` | `FAILED` | The bank did not confirm the account |
| `RECHARGE` | `RECHARGE_REQUESTED` | `FAILED` | The bank refused the charge |
| `RECHARGE` | `RECHARGE_REQUESTED` | `FAILED` | The recharge did not finish before its deadline |
| `RECHARGE` | `MEMBERSHIP_CHECKED` | `SUCCEEDED` | none |
| `RECHARGE` | `MEMBERSHIP_CHECKED` | `FAILED` | The member does not exist or is not valid |
| `RECHARGE` | `BANK_ACCOUNT_CHECKED` | `SUCCEEDED` | none |
| `RECHARGE` | `BANK_ACCOUNT_CHECKED` | `FAILED` | The bank did not confirm the account |
| `RECHARGE` | `BANK_CHARGED` | `SUCCEEDED` | none |
| `RECHARGE` | `BANK_CHARGED` | `IN_PROGRESS` | The bank has not confirmed the charge yet |
| `RECHARGE` | `BANK_CHARGED` | `IN_PROGRESS` | The bank refused the charge although the money moved, so a person settles it |
| `RECHARGE` | `BANK_CHARGED` | `FAILED` | The bank refused the charge |
| `RECHARGE` | `WALLET_INCREASED` | `SUCCEEDED` | none |
| `RECHARGE` | `RECHARGE_FAILED` | `FAILED` | The member has no registered bank account |
| `RECHARGE` | `RECHARGE_FAILED` | `FAILED` | membership-service did not confirm the member |
| `RECHARGE` | `RECHARGE_FAILED` | `FAILED` | The bank did not confirm the account |
| `RECHARGE` | `RECHARGE_FAILED` | `FAILED` | The bank refused the charge |
| `RECHARGE` | `RECHARGE_FAILED` | `FAILED` | The recharge did not finish before its deadline |
| `RECHARGE` | `CHARGE_ROLLED_BACK` | `SUCCEEDED` | none |
| `RECHARGE` | `CHARGE_ROLLED_BACK` | `IN_PROGRESS` | The bank has not confirmed the refund yet |
| `RECHARGE` | `CHARGE_ROLLED_BACK` | `FAILED` | The bank refused the refund |
| `REMITTANCE` | `REMITTANCE_REQUESTED` | `SUCCEEDED` | none |
| `REMITTANCE` | `REMITTANCE_REQUESTED` | `FAILED` | The sender does not exist or is not valid |
| `REMITTANCE` | `REMITTANCE_REQUESTED` | `FAILED` | The receiver does not exist or is not valid |
| `REMITTANCE` | `REMITTANCE_REQUESTED` | `FAILED` | The bank did not confirm the receiving account |
| `REMITTANCE` | `SENDER_DEBITED` | `SUCCEEDED` | none |
| `REMITTANCE` | `SENDER_DEBITED` | `FAILED` | money-service refused to take the amount from the sender's wallet |
| `REMITTANCE` | `RECEIVER_CREDITED` | `SUCCEEDED` | none |
| `REMITTANCE` | `RECEIVER_CREDITED` | `FAILED` | money-service refused to add the amount to the receiver's wallet |
| `REMITTANCE` | `BANK_TRANSFERRED` | `SUCCEEDED` | none |
| `REMITTANCE` | `BANK_TRANSFERRED` | `FAILED` | The bank refused the transfer |
| `REMITTANCE` | `SENDER_REFUNDED` | `SUCCEEDED` | none |
| `REMITTANCE` | `SENDER_REFUNDED` | `FAILED` | money-service refused the refund of the sender and a person closed it |
| `PAYMENT` | `PAYMENT_REQUESTED` | `SUCCEEDED` | none |
| `PAYMENT` | `PAYMENT_REQUESTED` | `FAILED` | The payer does not exist or is not valid |
| `PAYMENT` | `PAYMENT_REQUESTED` | `FAILED` | The merchant does not exist, is not valid or is not a corporate member |
| `PAYMENT` | `PAYMENT_REQUESTED` | `FAILED` | The merchant is switched off |
| `PAYMENT` | `PAYER_DEBITED` | `SUCCEEDED` | none |
| `PAYMENT` | `PAYER_DEBITED` | `FAILED` | money-service refused to take the price from the payer's wallet |
| `SETTLEMENT` | `SETTLEMENT_STARTED` | `SUCCEEDED` | none |
| `SETTLEMENT` | `SETTLEMENT_STARTED` | `IN_PROGRESS` | The merchant has no registered bank account, so the payment waits for a later run |
| `SETTLEMENT` | `SETTLEMENT_STARTED` | `IN_PROGRESS` | The bank account of the merchant is not valid, so nothing is sent and the payment waits for a later run |
| `SETTLEMENT` | `MERCHANT_PAID_OUT` | `SUCCEEDED` | none |
| `SETTLEMENT` | `MERCHANT_PAID_OUT` | `FAILED` | The bank refused the payout to the merchant |
| `SETTLEMENT` | `PAYMENT_SETTLED` | `SUCCEEDED` | none |
| `REFUND` | `REFUND_REQUESTED` | `SUCCEEDED` | none |
| `REFUND` | `PAYER_REFUNDED` | `SUCCEEDED` | none |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYMENT_NOT_PAID` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYOUT_STARTED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUND_WINDOW_EXPIRED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUND_LIMIT_REACHED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUND_OVER_THE_PAYMENT` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUNDABLE_AMOUNT_CHANGED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYMENT_DEBIT_NOT_IN_LEDGER` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYMENT_DEBIT_OF_ANOTHER_PAYER` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `PAYMENT_REFUNDED_OTHERWISE` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `LEDGER_REFUSED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `CLOSED_BY_STAFF` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUNDS_DISABLED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUND_EVIDENCE_REQUIRED` |
| `REFUND` | `PAYER_REFUNDED` | `FAILED` | `REFUSED_BY_APPROVER` |
| `REFUND` | `PAYER_REFUNDED` | `IN_PROGRESS` | The payer has no wallet to receive the refund, so it waits for staff |

The service logs, traces and serves `http_server_requests_seconds` the way money-aggregation-service does, and the pool metrics the way remittance-service does. It serves the consumer metrics below, which the Kafka panels of the dashboard Service overview read.
