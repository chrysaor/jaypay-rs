# Operations

What is observed, which alert reaches whom and what an operator does. The detail is in [observability](../observability.md), [alerts](../alerts.md), the [runbooks](../runbooks/README.md), [flow states](../flow-states.md) and [load](../load.md).

## Current Architecture

```mermaid
flowchart LR
  services[Services] -->|traces over OTLP, logs from stdout| collector[OpenTelemetry Collector]
  collector --> clickhouse[(ClickHouse)]
  services -->|metrics| prometheus[(Prometheus)]
  prometheus -->|rules| alertmanager[Alertmanager]
  alertmanager --> channels[Slack and Discord]
  clickhouse --> grafana[Grafana]
  prometheus --> grafana
  operator[Operator] --> grafana
  operator --> consoles[Admin console and settlement site]
```

Current.

- **Signals**: JSON logs and traces in ClickHouse for 72 hours, each cluster has its own Prometheus for one workload environment. The retention target is 3 days in Local, 7 in Dev and 35 in Prod. See the [isolation runbook](../runbooks/observability-isolation.md) for storage and evidence checks. A log line carries the trace id of its request. Kubernetes application traces carry the pod UID and Deployment revision. Use the [Dev rollout rehearsal](../runbooks/rollout-dev.md) to exercise the decision with supplied counts and check them against a stage plan. The Dev payment job scrapes ready Pods by IP and records HTTP 5xx burn rates for rehearsal. Revision-level SLO evidence still needs a trusted revision mapping, complete metrics and longer retention. The [payment budget report](../runbooks/payment-budget.md) evaluates supplied daily counts offline. Observed counts require matching daily environments and continuous coverage for each declared payment replica. The optional Pod check compares supplied coverage, revision and image digest for each Pod UID in both groups. A Dev replay checks simulated Pod and EndpointSlice records against release manifests and raw Prometheus samples for a stable window.
- **Alerts**: every rule has a severity. `critical` means money moved wrongly or stopped for everyone and a person acts now, `warning` means work waits for a person. Alertmanager groups, holds back what another alert explains, and delivers to Slack and Discord.
- **Work that waits for a person**: every flow that does not end by itself has a state, a list on a page and an action that stores who acted, why and with which proof. The [runbooks](../runbooks/README.md) cover settlement, the payout stop, the reconciliation of the ledger, the reconciliation of a merchant, refund controls, approval by amount, the limits of the payouts, the handover of the payout authority and a payout control after a recovery.
- For a payout budget change, record a reason and reference in the money-service database. A new request and its approval require enforced payout budget control, an active global `STAFF` stop and no reconciliation run deciding the next payout round. See the [payout budget limits runbook](../runbooks/payout-budget-limits.md).
- **Health**: readiness follows PostgreSQL and liveness does not, so a database that stops takes a pod out of traffic without a restart.
- **Protection**: a service refuses work over 64 requests at once, and a request that gets no connection or no lock is told to come again.
- **Traffic**: a generator keeps making top-ups, remittances and payments in every environment but production, so the dashboards and alerts have something to show.
- **After an incident**: a bug that reached `main` or passed the gate gets a [retrospective](../retrospectives/README.md) in the pull request that fixes it.

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| Every alert rule fires when it should | Verified | `promtool` runs a test for each rule in the `charts` step |
| Each alert has one operator area | Verified | The `charts` step checks the [inventory](../alert-areas.json) against all alert rules. Delivery still follows severity. |
| An incident stays visible when checks go stale | Partial | The [offline projection](../alerts.md#reading-a-series-during-an-outage) keeps an open problem and unknown coverage together. The live page is pending. |
| An alert is delivered by severity | Verified | `scripts/verify/check-alert-delivery.sh` against a local server that records the messages. No check sends to a real workspace |
| Every state a flow can stop in has a list and an action | Partial | The Gaps of [flow states](../flow-states.md#gaps): one is open, [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| The payout control is recovered after a restore of money-service | Partial | The request that adopts the new incarnation runs in `tests/payout_adoption.rs` of payment-service. Nothing was rehearsed on a restored database, [#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| The stack follows 300 top-ups a second | Verified | The measurement of 2026-12-11 in [load](../load.md): one instance of each service, Compose, one machine |
| A database that stops for 5 seconds fails no request | Verified | The same page, at 160 top-ups a second, with a caller that tries again |
| Payments to one merchant at 500 a second | Partial | Not followed, [#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| payment-service and remittance-service stay under their memory limit under load | Partial | They start again, [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| The data is restored after a loss | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240). Nothing copies the data volume today |
| A flow id leads to its logs and its trace | Planned | [#211](https://github.com/chrysaor/jaypay-rs/issues/211) |
| The logs have a retention policy beyond 72 hours | Planned | [#145](https://github.com/chrysaor/jaypay-rs/issues/145) |
| A goal for availability or latency is stated and measured | Planned | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| Someone is on call | Not Implemented | One maintainer |

## Target Architecture

- A restore to a point in time is drilled, and the money is checked after it, [#240](https://github.com/chrysaor/jaypay-rs/issues/240).
- A flow id leads to its logs and its trace, [#211](https://github.com/chrysaor/jaypay-rs/issues/211), and the level of every log call is reviewed, [#144](https://github.com/chrysaor/jaypay-rs/issues/144).
- Calls between services get a circuit breaker, [#220](https://github.com/chrysaor/jaypay-rs/issues/220).
- A check runs the stack slow, with restarts and a stepping clock, before a release, [#344](https://github.com/chrysaor/jaypay-rs/issues/344).
- Measure the initial objectives before using them for alerts.

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | JSON logs on stdout, traces over OTLP, and the Collector reads the container log files | [0003](../decisions/archive/0.10.0/0003-logs-on-stdout-traces-over-otlp.md), [0004](../decisions/archive/0.10.0/0004-collector-reads-the-stdout-of-rust-services.md) |
| 0.12.0 | Readiness follows PostgreSQL and liveness does not | [0026](../decisions/archive/0.12.0/0026-readiness-follows-postgresql-and-liveness-does-not.md) |
| 0.12.0 | A traffic generator runs in every environment but production | [0031](../decisions/archive/0.12.0/0031-a-traffic-generator-runs-in-every-environment-but-production.md) |
| 0.14.0 | A worker outlives a panic and counts it | [0059](../decisions/archive/0.14.0/0059-a-worker-outlives-a-panic-and-counts-it.md) |
| 0.15.0 | Alerts reach Slack and Discord through Alertmanager, by severity | [0081](../decisions/archive/0.15.0/0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md) |
| 0.15.0 | A pool of ten connections, and one second for a lock | [0098](../decisions/archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md), [0100](../decisions/archive/0.15.0/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) |
| 0.17.0 | A service works on 64 requests at once, and a statement runs for ten seconds at most | [0125](../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md), [0123](../decisions/archive/0.17.0/0123-a-statement-runs-for-ten-seconds-at-most.md) |

## Next Steps

- [#449](https://github.com/chrysaor/jaypay-rs/issues/449) and [#488](https://github.com/chrysaor/jaypay-rs/issues/488): memory and the balance row under load.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): the restore drill.
- [#211](https://github.com/chrysaor/jaypay-rs/issues/211), [#144](https://github.com/chrysaor/jaypay-rs/issues/144) and [#145](https://github.com/chrysaor/jaypay-rs/issues/145): logs.
- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): the slow stack before a release.
- [#425](https://github.com/chrysaor/jaypay-rs/issues/425): a merchant that owes more than it is owed.
