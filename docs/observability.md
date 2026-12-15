# Observability

What the services write as logs, traces and metrics, how the stack collects them, and how to change a log level. [alerts.md](alerts.md) lists the alerts and what to do about each.

## Logs, traces and metrics of a service

The service writes one JSON line per log event to stdout, with `timestamp`, `level`, `target`, `message`, the `fields` of the event, and the `trace_id` and `span_id` of the request it belongs to. It sends its spans over OTLP HTTP to the Collector and carries the trace to membership-service and money-service in the `traceparent` header. It sends no logs over OTLP. The Collector reads the lines from the container log file, see [The Collector reads the stdout of a Rust service](#the-collector-reads-the-stdout-of-a-rust-service), and writes them to `otel.otel_logs`, where the Grafana dashboards of logs and traces show them.

### The Collector reads the stdout of a Rust service

`infra/docker/otel-collector/config.yaml` has a `file_log` receiver next to the `otlp` one, and both feed the logs pipeline that writes to ClickHouse. Of each JSON line it takes `timestamp` as the time of the record, `level` as `SeverityText` and its severity number, `trace_id` and `span_id` as `TraceId` and `SpanId`, `target` as `ScopeName`, which the dashboards show as the logger, `message` as `Body`, and each of the `fields` as an attribute. A line that is not JSON, such as a panic message on stderr, is stored with the whole line as `Body` and the time the container runtime wrote it. The resource carries `service.name` and `deployment.environment.name`, so the queries of the dashboards find a service by `ServiceName` and the Environment variable.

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

- At the start of each minute, `RECONCILE_EVERY`, one money-service claims the minute and reconciles the ledger the same way, and every instance then reads the completed run of any instance with the newest read from `ledger_reconciliation_run` and keeps it for Prometheus, see [flow-states.md](flow-states.md#reconciliation-of-the-ledger). The gauges `jaypay_ledger_difference`, `jaypay_ledger_mismatched_wallets`, `jaypay_ledger_mismatched_account_balances`, `jaypay_ledger_mismatched_reserved` and `jaypay_ledger_unbalanced_entries` carry the numbers of that run, `jaypay_ledger_clearing_oldest_item_age_seconds` the age of the oldest open item of each clearing account, labelled `account`, or 0 when none is open, and `jaypay_ledger_reconciled_timestamp_seconds` when the run ended. `jaypay_ledger_reconciliation_findings`, labelled `invariant` and `currency`, carries the count of each finding of that run, see [`GET /ledger/reconciliation/runs`](api-contract.md#get-ledgerreconciliationruns), and has no series for what the run did not find. The currency is empty for a finding over every currency. None of them exists before the first run completes, and a run that does not complete changes none of them. `jaypay_ledger_reconciliation_runs_total`, labelled `reason`, `outcome` and `result`, counts the runs this instance ended, `jaypay_ledger_reconciliation_duration_seconds`, labelled `reason`, how long they took, and `jaypay_ledger_reconciliation_fenced_total` the reads that ended after their run was abandoned, whose result was not kept. From the database every instance serves `jaypay_ledger_reconciliation_last_success_timestamp_seconds`, labelled `reason`, the end of the latest completed run, `jaypay_ledger_reconciliation_unverified_age_seconds`, the time since the read of the latest run that passed, `jaypay_ledger_reconciliation_slots_missed`, the minutes of the last hour that no instance claimed, and `jaypay_ledger_reconciliation_running`, the runs the database holds as running. A run that does not complete logs a `WARN` with its id and why. In `infra/docker/prometheus/alerts.yml`, `LedgerDoesNotReconcile` fires while the difference or the count of mismatched wallets is not 0, `LedgerEntryUnbalanced` while an entry does not balance, `LedgerNotReconciled` once no run completed for 5 minutes, or for 3 minutes no money-service reports a reconciliation at all, and `LedgerReconciliationSlotsMissed` while more than 5 minutes of the last hour were not claimed for 10 minutes. `BankTransferNotConfirmed` fires while the oldest item in `BANK_TRANSFER_CLEARING` is older than an hour, a payout or a bank transfer the bank has not confirmed. A balance in a clearing account, and any item in `DIRECT_TOP_UP_CLEARING`, raise no alert. Decision [0058](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0058-ledger-reconciled-on-a-schedule-for-its-alerts.md).
- After each comparison of the bank balance and each verification of its sums, money-service keeps for Prometheus `jaypay_bank_balance_sums_state`, labelled `state` with `VERIFIED`, `UNVERIFIED`, `VERIFICATION_FAILED` and `SUM_MISMATCH`, which is 1 for the state of the sums the next comparison adds to and 0 for the others, and stays `SUM_MISMATCH` from a mismatch until a verification finds kept sums equal to the ledger, whatever a comparison keeps and whatever fails meanwhile, and 0 for all four while no sums are kept, and `jaypay_bank_balance_sums_not_verified_seconds`, the time since the start of the last verification that found the kept sums equal to the whole ledger, counted from the first kept sums while none was verified and 0 while no sums are kept. Neither exists before the first read that succeeds. In `alerts.yml`, `BankBalanceSumsMismatch` fires while the state is `SUM_MISMATCH`, and `BankBalanceSumsNotVerified` once that time is over 2 days. A verification logs an `INFO` when the sums are verified, an `ERROR` with the error when it failed and an `ERROR` with both sets of sums when they differ, and a `WARN` when it summed the ledger and wrote nothing because a comparison held its lock for over 60 seconds. While the state is `SUM_MISMATCH` each comparison logs a `WARN` that says it summed the whole ledger again and keeps no sums, and a day that explains everything on sums that are not verified logs an `INFO` that it closes no difference. No gauge of its own counts the days compared that way: `jaypay_bank_balance_sums_state{state="SUM_MISMATCH"}` is the quarantine, and a day whose whole ledger was not summed in time is in `jaypay_bank_balance_days_not_compared`. The states are in [flow-states.md](flow-states.md#balance-of-the-bank).
- At start and every `WATCH_EVERY`, 30 seconds, money-service reads what the automatic recovery gave up or cannot finish and keeps it for Prometheus: `jaypay_recharge_rollbacks_unconfirmed`, the top-ups stored as `ROLLBACK_UNCONFIRMED`, `jaypay_recharges_needing_review`, those of them the saga stopped asking the bank about, `jaypay_outbox_messages` and `jaypay_outbox_oldest_message_age_seconds`, the messages in `outlast_outbox` and the time since the oldest was published, which a retry does not reset, `jaypay_wallet_recharged_set_aside`, the `wallet-recharged` messages a person set aside and did not send again, `jaypay_recharge_notice_events_behind`, `jaypay_recharge_notice_oldest_event_age_seconds` and `jaypay_recharge_notice_parts_stopped`, the wallet events the part of the recharge notices that is furthest behind has not read, the age of the oldest of them and the parts whose last read failed, `jaypay_deadlines_failed`, the deadlines that are marked failed, and `jaypay_deadline_oldest_overdue_seconds`, the time since the oldest deadline that can still run was first due, which a retry does not reset. An age is 0 when nothing waits. None of them exists before the first read that succeeds, and a read that fails logs a `WARN` and changes none. In `alerts.yml`, `RechargeRollbackUnconfirmed` fires while a top-up is `ROLLBACK_UNCONFIRMED`, `OutboxMessageWaits`, `RechargeNoticesWait` and `DeadlineOverdue` while the age is over 5 minutes, `RechargeNoticesStopped` while a part failed its reads for 5 minutes, and `DeadlineFailed` while a deadline is failed. The deadline worker tries a deadline `RECHARGE_DEADLINE_ATTEMPTS` times, 10: a deadline that fails runs again after 1 second, doubling up to `SWEEP_EVERY`, 30 seconds, and after the tenth failure, about 2 and a half minutes later, it is marked failed, `DeadlineFailed` fires and its top-up is on the review list. A deadline that is still retried raises `DeadlineOverdue`, 5 minutes after it was first due. See decision [0061](decisions/archive/0051-0100/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md). `FlowStepsDropped` fires for 10 minutes after a service dropped a flow step.
- money-service runs these workers in the background of each instance: the four dispatchers of the saga steps, `recharge-steps`, the dispatcher that sends credited top-ups to Kafka, `wallet-recharges`, the dispatcher that sends the facts of the ledger to Kafka, `ledger-facts`, the deadline worker, `recharge-deadlines`, and the rounds `reconcile`, `compare-bank-balance`, `verify-bank-balance-sums`, `watch-what-gave-up`, `expire-holds`, `approvals` and the hourly delete `forget-ended-recharges`. None of them ends with a panic, see decision [0059](decisions/archive/0051-0100/0059-a-worker-outlives-a-panic-and-counts-it.md). A call of a step, a send to Kafka or a deadline that panics is retried like one that failed: its row gets its lease back at once, the attempt counts, the delay grows and `last_error` begins with `panicked: `, while the worker goes on with the other rows. A panic anywhere else in a worker, and a worker that returns, starts the worker again after `RESTART_AFTER`, 5 seconds, with an `ERROR` that names it. `jaypay_worker_panics_total`, labelled `worker` with the names above, counts the panics each outlived since the process started and is 0 from the start, and `WorkerPanicked` in `alerts.yml` fires for 10 minutes after a panic. The count is kept in the process, so it starts again at 0 when the process restarts.
- Every `EXPIRE_HOLDS_EVERY`, 30 seconds, the worker `expire-holds` of each money-service ends the open holds past their time as `EXPIRED`, oldest first and one transaction for each hold, and logs each at `INFO` with its `hold_key`. A hold it cannot end, because what its wallet reserves is less than the hold or a row stayed locked past the limit, logs a `WARN` with its `hold_key` and the error and stays open, and the round goes on with the holds after it and tries that one again 30 seconds later. The read of every `WATCH_EVERY` keeps `jaypay_holds_past_their_time`, the open holds past their time, and `jaypay_hold_oldest_past_its_time_seconds`, the time since the oldest of them passed it, 0 when there is none, and `HoldNotExpired` in `alerts.yml` fires while that time is over 5 minutes.
- `jaypay_entries_not_posted` counts the rows of `entry_not_posted` that no staff member closed, read with the other gauges of what gave up. Each is an entry the code built that cannot be posted: money-service logs an `ERROR` with its `entry_key` and the reason, the request answers 500 `ENTRY_NOT_POSTABLE`, and `EntryNotPosted` alerts while the count is above 0.
- The other services start their background rounds the same way, through `Workers` in `backend/libs/common/src/workers.rs`, which money-service uses too: payment-service runs `sweep`, `settle`, `reconcile-merchants` and `fill-public-ids`, remittance-service `sweep`, money-query-service `forget-handled-recharges` and event-flow-service `forget-ended-flows`. A round that panics or returns starts again after `RESTART_AFTER`, and `jaypay_worker_panics_total` of that service counts its panics under its name. The exceptions are in [limitations.md](limitations.md), under Background tasks.

## Metrics of remittance-service

The service logs, traces and serves `http_server_requests_seconds` and `http_client_requests_seconds` the way money-aggregation-service does. It also serves `db_pool_connections_active`, `db_pool_connections_idle`, `db_pool_connections_pending` and `db_pool_connections_max` for its pool, so the pool panels of the dashboard Service overview show it. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

## Metrics of payment-service

The service logs, traces and serves `http_server_requests_seconds`, `http_client_requests_seconds` and the `db_pool_connections_*` gauges the way remittance-service does, and `jaypay_settlement_payouts_stopped` as above. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

Each run of `settle` adds one to `jaypay_settlement_runs_total`, labelled `outcome` with how it ended: `PAID_OUT` it reached every payable payment, `ACCOUNTS_UNANSWERED` it did but banking-service did not answer about the account of a merchant, or the lookups banking-service did not answer took 30 seconds and it did not ask, and the payments of that merchant wait for the next run, `NOTHING_TO_PAY`, `PAYOUTS_STOPPED` a payout stop is in force, `LEDGER_NOT_RECONCILED` it stored a payout stop, `LEDGER_UNREAD` and `MERCHANT_LEDGERS_UNREAD` money-service did not answer the reconciliation of the ledger or the ledger of each merchant, so it paid nothing, and `STORE_FAILED` the payment store failed and the run ended there with the `ERROR` `Settlement stopped this run, because the payment store failed`. A run that pays nothing logs a `WARN` with the reason too, but the counter stays in Prometheus after the logs of a stack are gone, see [#547](https://github.com/chrysaor/jaypay-rs/issues/547). The counter starts again at 0 when the service starts.

payment-service gives a public id to the rows of `payment`, `refund` and `payout` that have none: the rows made before release 0.20.0, and the rows the release before still writes while both releases run, step 3 of [#557](https://github.com/chrysaor/jaypay-rs/issues/557).

- The worker `fill-public-ids` of each instance walks each of the three tables by its key, 500 keys every second, up to the key that was last when the pass started, and then starts again at the first key, so a row written or skipped during a pass is taken by the next however fast rows come. A step reads only the rows of its 500 keys, so it needs no index on `public_id`, which has none, decision [0160](decisions/0160-the-public-id-columns-come-without-an-index-until-a-read-by-public-id-needs-one.md). A table of ten million keys takes about five and a half hours a pass.
- A step of one table is one transaction, and a table that fails leaves the other two going. It locks the rows without a public id among its keys with `FOR UPDATE SKIP LOCKED`, writes a UUID v7 that the service makes to each, where `public_id` is still null, and commits. It waits for no row that another transaction holds and takes that row in the next pass. An id once written is never written again, so the instances fill the same table at once and the fill can start again at any time.
- `jaypay_payment_public_ids_missing`, labelled `table` with `payment`, `refund` or `payout`, is how many rows of the table had no public id at the last count of that instance. The instance counts each time a pass of the table ends, after the step has written its rows, because a count reads the whole table: a count that fails or times out stops no step. The series is not served before the first pass ends.
- `public_id` becomes `NOT NULL`, step 4 of #557, only when the gauge is 0 for the three tables on every instance, and is still 0 after one more pass that started after the last instance of the release before stopped. While that release runs, the gauge rises again with each row it writes.

## Metrics of wallet-service

- At start and every `WATCH_EVERY`, 30 seconds, the worker `watch-what-gave-up` of each wallet-service reads `outlast_outbox` and `outlast_deadline` of the database `wallet` and keeps for Prometheus `jaypay_outbox_messages`, `jaypay_outbox_oldest_message_age_seconds`, `jaypay_deadlines_failed` and `jaypay_deadline_oldest_overdue_seconds`, with the same meaning as for money-service. `OutboxMessageWaits`, `DeadlineOverdue` and `DeadlineFailed` read them by `service`, see [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md).
- wallet-service runs these workers in the background of each instance: the dispatcher of the saga steps, `top-up-steps`, the deadline worker, `top-up-deadlines`, and the rounds `watch-what-gave-up`, `count-parked-records` and the hourly delete `forget-taken-entries`, which deletes the ids of the facts of the ledger it took more than 30 days ago from `outlast_inbox`.
- wallet-service reads `jaypay.ledger.entries` as the group `wallet-service`, so it serves `kafka_consumer_records_handled_total`, `kafka_consumer_records_behind`, `kafka_consumer_partitions_read` and `kafka_consumer_loop_turned_seconds` for that topic, see [Kafka readers](#kafka-readers), and `jaypay_kafka_parked_records`, which `KafkaRecordParked` reads. It logs at `INFO` "The fact of an entry of the ledger moved a top-up before the answer of the ledger did" when a fact moved a top-up, with `request_id`, `event_id` and `posted`, at `WARN` "An entry of the ledger names a top-up with another amount or member, so it moves nothing" for a fact whose amount or member differs from the top-up of its `requestId`, and at `WARN` "Could not take an entry of the ledger, so it is read again later" when PostgreSQL did not take it.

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

## Kafka readers

A service that reads a topic with the consumer of `backend/libs/common/src/consumer.rs` serves `kafka_consumer_partitions_read` with the labels `group` and `topic`: the partitions the group gave the instance at its last assignment, an empty one included, and 0 after a reader that counted stopped. It changes when the reader takes a rebalance from the queue of its client, and every 10 seconds, when the reader compares the partitions it reads with the ones the client holds, starts the missing ones and stops the others. A record that comes outside the queue of its partition starts the reading of that partition again, from the lowest record of it not handled yet. The same series `kafka_consumer_loop_turned_seconds` gives the Unix time at which the loop that takes from that queue last turned, at least once in 10 seconds, and it moves while Kafka cannot be reached, because the loop waits on no call to Kafka, [#576](https://github.com/chrysaor/jaypay-rs/issues/576). `KafkaReaderLoopStopped` fires when it has not moved for two minutes. A reader whose topic does not exist yet, or whose first join never finished, serves no such series. `KafkaGroupReadsNoPartition` fires when the instances of a service that serve it read no partition of its topic for ten minutes. The reader logs an error the client answers with once in 10 seconds for each kind of error, with the number of the same kind it left untold, and logs what it left untold once the client answered no error for 10 seconds. How the reader shares the partitions and keeps the offsets is in [flow-states.md](flow-states.md).

## Failure paths between services

Each row is a call that a flow moving money makes to another service, and each column one way the call fails:

- Lost answer: no answer arrived, because the connection failed, the call ran past its timeout, or the answer was cut off before its end. The other service may have done the work. The caller cannot tell, so the flow asks again under the same id or asks the bank, and the sweeps and alerts of [flow-states.md](flow-states.md) follow it.
- 5xx: the other service answered 5xx and did nothing.
- Repeat after a change: a party changed after the first request, and the same request was sent again.

`HttpClient` in `backend/libs/common/src/http_client.rs` counts every call in `http_client_requests_seconds` by route, status and outcome, and Prometheus adds the caller as `service`, so a cell is the rate of the series it names. The dashboard JayPay flows shows these two columns by caller and route, and the repeats below by service, request and answer. `scripts/verify/check-docs.py` fails when a route that the adapters `banking.rs`, `money.rs` and `membership.rs` of these services call is missing here, or a row names a call they no longer make.

| Caller | Call | Lost answer | 5xx | Repeat after a change |
| --- | --- | --- | --- | --- |
| `money-service` | `/banking/account/{membershipId}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/account/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/account/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `money-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, an inquiry sends nothing |
| `money-service` | `/banking/firmbanking/recharge` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `money-service` | `/banking/firmbanking/recharge/rollback` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge/rollback", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge/rollback", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `money-service` | `/banking/info` | `http_client_requests_seconds_count{service="money-service", uri="/banking/info", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/info", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `money-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="money-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/banking/account/{membershipId}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/account/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/account/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/banking/firmbanking/close-as-not-paid` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/close-as-not-paid", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/close-as-not-paid", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/request` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/request", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/request", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/void` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/void", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/ledger/bank-claims/paid-twice` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/bank-claims/paid-twice", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/bank-claims/paid-twice", outcome="SERVER_ERROR"}` | not counted, money-service answers a claim that is already in that state without a counter |
| `payment-service` | `/ledger/bank-claims/recover` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/bank-claims/recover", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/bank-claims/recover", outcome="SERVER_ERROR"}` | not counted, money-service answers a claim that is already in that state without a counter |
| `payment-service` | `/ledger/merchants` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/merchants", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/merchants", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/ledger/payouts` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="PAYOUT"}` |
| `payment-service` | `/ledger/payouts/confirm` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts/confirm", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts/confirm", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="PAYOUT_CONFIRMATION"}` |
| `payment-service` | `/ledger/reconciliation` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/reconciliation", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/reconciliation", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/ledger/refunds` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/refunds", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/refunds", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="REFUND"}` |
| `payment-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="payment-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/money/decrease` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE"}`, together with the other caller of this route |
| `payment-service` | `/money/decrease/void` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE_VOID"}`, together with the other caller of this route |
| `remittance-service` | `/banking/firmbanking/close-as-not-paid` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/close-as-not-paid", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/close-as-not-paid", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/request` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/request", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/request", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/void` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/void", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/info` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/info", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/info", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `remittance-service` | `/ledger/bank-claims/answer` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/answer", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/answer", outcome="SERVER_ERROR"}` | not counted, money-service answers a claim that holds the same answer without a counter |
| `remittance-service` | `/ledger/bank-claims/recover` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/recover", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/recover", outcome="SERVER_ERROR"}` | not counted, money-service answers a claim that is already in that state without a counter |
| `remittance-service` | `/ledger/transfers/confirm` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/transfers/confirm", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/transfers/confirm", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="TRANSFER_CONFIRMATION"}` |
| `remittance-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="remittance-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `remittance-service` | `/money/decrease` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE"}`, together with the other caller of this route |
| `remittance-service` | `/money/decrease/void` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE_VOID"}`, together with the other caller of this route |
| `remittance-service` | `/money/increase` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="INCREASE"}` |
| `remittance-service` | `/money/increase/void` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="INCREASE_VOID"}` |
| `remittance-service` | `/money/refund` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/refund", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/refund", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="REFUND"}` |
| `wallet-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, an inquiry sends nothing |
| `wallet-service` | `/banking/firmbanking/recharge` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/recharge", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/recharge", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `wallet-service` | `/banking/firmbanking/recharge/rollback` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/recharge/rollback", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/firmbanking/recharge/rollback", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `wallet-service` | `/banking/info` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/info", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/banking/info", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `wallet-service` | `/ledger/top-ups/{requestId}/credit` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/credit", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/credit", outcome="SERVER_ERROR"}` | not counted, the ledger answers `BEFORE` from the step it took without a counter |
| `wallet-service` | `/ledger/top-ups/{requestId}/hold` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/hold", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/hold", outcome="SERVER_ERROR"}` | not counted, the ledger answers `BEFORE` from the step it took without a counter |
| `wallet-service` | `/ledger/top-ups/{requestId}/release` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/release", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/release", outcome="SERVER_ERROR"}` | not counted, the ledger answers `BEFORE` from the step it took without a counter |
| `wallet-service` | `/ledger/top-ups/{requestId}/void` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/ledger/top-ups/{requestId}/void", outcome="SERVER_ERROR"}` | not counted, the ledger answers `BEFORE` from the step it took without a counter |
| `wallet-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="wallet-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="wallet-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |

The service that takes a repeated request counts it in `jaypay_repeated_requests_total`, by `request`, the kind of request it holds a row for, and `answer`: `SAME_REQUEST` when the earlier row holds the same content and the service answers from it, `OTHER_CONTENT` when it refuses the request id because the content differs. money-service, payment-service and remittance-service decide this in their application layer, and the series they can write are listed [below](#the-series-of-jaypay_repeated_requests_total). A cell of this column does not match its row one to one in three ways:

- The count is kept by the service that is called, which does not know the caller. The two rows of `/money/decrease` share the series of `DECREASE`, and a direct request from the gateway to the same route is counted with them.
- banking-service answers a repeated transfer, recharge, void or close from its earlier row and has no counter, so the rows that call it are not counted.
- A read changes nothing, so a repeat of it has nothing to count.

payment-service and remittance-service count the repeats of the payments and remittances that the gateway sends them under `PAYMENT` and `REMITTANCE`. No row of this table calls them, because they are where the flows start.

### The series of jaypay_repeated_requests_total

Each label of `jaypay_repeated_requests_total` is a fixed string in the code, never a request id or a member id, so the series are the kinds of request that `Repeatable` names in `backend/services/<service>/src/application.rs` with the answers they can get: at most 20 series in each environment, 16 from money-service, 2 from payment-service and 2 from remittance-service. A confirmation of a payout or a transfer names only the earlier entry, so it can only be the same request. `scripts/verify/check-docs.py` reads the names of `Repeatable` in these services and fails when this table misses one or lists one the code no longer names, when a row of the failure path table names a request money-service does not count, and when the number above differs from its rows.

| Service | Request | Answer |
| --- | --- | --- |
| `money-service` | `DECREASE` | `SAME_REQUEST` |
| `money-service` | `DECREASE` | `OTHER_CONTENT` |
| `money-service` | `INCREASE` | `SAME_REQUEST` |
| `money-service` | `INCREASE` | `OTHER_CONTENT` |
| `money-service` | `INCREASE_VOID` | `SAME_REQUEST` |
| `money-service` | `INCREASE_VOID` | `OTHER_CONTENT` |
| `money-service` | `DECREASE_VOID` | `SAME_REQUEST` |
| `money-service` | `DECREASE_VOID` | `OTHER_CONTENT` |
| `money-service` | `PAYOUT` | `SAME_REQUEST` |
| `money-service` | `PAYOUT` | `OTHER_CONTENT` |
| `money-service` | `PAYOUT_CONFIRMATION` | `SAME_REQUEST` |
| `money-service` | `RECHARGE` | `SAME_REQUEST` |
| `money-service` | `RECHARGE` | `OTHER_CONTENT` |
| `money-service` | `REFUND` | `SAME_REQUEST` |
| `money-service` | `REFUND` | `OTHER_CONTENT` |
| `money-service` | `TRANSFER_CONFIRMATION` | `SAME_REQUEST` |
| `payment-service` | `PAYMENT` | `SAME_REQUEST` |
| `payment-service` | `PAYMENT` | `OTHER_CONTENT` |
| `remittance-service` | `REMITTANCE` | `SAME_REQUEST` |
| `remittance-service` | `REMITTANCE` | `OTHER_CONTENT` |
