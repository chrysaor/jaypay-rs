<p align="center"><img src="docs/images/jaypay.svg" alt="JayPay" width="300"></p>

# JayPay

[![CI](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml?query=branch%3Amain)
[![Security](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml/badge.svg?branch=main)](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml?query=branch%3Amain)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**JayPay is a Rust payment platform for testing what happens to money when a request fails halfway through.**

A customer tops up a wallet. The bank debits the account, but its reply never arrives. Can a second server finish the request without charging the customer twice? Can an operator tell where the money went?

This portfolio project covers wallet top-ups, payments, refunds, remittances and merchant payouts using a **simulated bank**. No real money moves. One maintainer develops JayPay with coding agents.

[Run locally](#quick-start) · [Trace a top-up](#trace-a-top-up) · [Architecture](#architecture) · [Evidence](#evidence) · [1.0 proposal](#proposed-checks-for-10) · [Screenshots](#product-walkthrough)

## Trace a top-up

Follow the same `requestId` across the workflow and the double-entry ledger. The arrows below show the order of the steps. **wallet-service** coordinates the calls.

![Current top-up recovery. A bank inquiry can lead to a credit, a hold for review or a rollback.](docs/images/top-up-recovery.svg)

| Question | Where to look |
| --- | --- |
| Who owns the request? | The [gateway](docs/system-reference.md) routes `POST /api/money/money/increase-eda` to **wallet-service**. It records the [workflow](docs/flow-states.md#how-wallet-service-does-it) and claims the request in **money-service** before asking **banking-service** to debit the account. |
| What survives a restart? | [Outlast](https://github.com/chrysaor/outlast) stores workflow progress in PostgreSQL. The [wallet tests](docs/testing.md#wallet-service) cover retries on a second instance and show that a conflicting claim prevents a bank call. |
| Where is the money? | **money-service** records the ledger entries. When the workflow reaches `ReviewNeeded`, the ledger holds the amount in `RECHARGE_SUSPENSE`. The [operator procedure](docs/flow-states.md#review-of-a-top-up-of-wallet-service) describes how to check the bank evidence and resolve the hold. |

## Architecture

### Current

One gateway serves six sites and routes requests to nine Rust services. Eight have their own PostgreSQL database. Services call each other over HTTP. Kafka carries workflow events and ledger entries to independent readers.

![JayPay today: six sites behind the gateway, the nine services it routes to, eight with a PostgreSQL database of their own, Kafka, Keycloak, Vault, ClickHouse and the observability stack](docs/diagrams/overview.svg)

[Service responsibilities](docs/services.md) · [Routes, stores and topics](docs/system-reference.md) · [Architecture in English](docs/architecture/README.md) · [Korean](docs/architecture/ko/README.md) · [Japanese](docs/architecture/ja/README.md)

### Target

The [target architecture](docs/architecture/README.md#the-target-we-build-toward) puts each financial decision and its journal entry in one ledger transaction. Workflows can repeat a command with the same identity. Reports and webhooks follow committed entries, and independent checks compare them with bank statements.

![Target ledger transaction, publication to Kafka and independent comparison with bank statements.](docs/images/ledger-target.svg)

[Detailed target diagram with all workflows, event types and readers](docs/images/goal-architecture.svg)

## Evidence

- **Failure tests.** The [coverage table](docs/testing.md#fault-guarantee-evidence) links duplicate requests, lost replies and process crashes to tests and identifies partial coverage. The [flow inventory](docs/flow-states.md#gaps) lists unresolved cases.
- **Measured throughput.** In two local runs on 11 December 2026, one instance per service completed 299.98 top-ups per second at an offered rate of 300. The p99 latencies were 103 ms and 61 ms. The client retried refusals. The stack fell behind at 600. See the [workload and limits](docs/load.md).
- **Incident review.** A service ran out of memory while holding waiting requests. The [retrospective](docs/retrospectives/2026-12-11-a-service-held-every-request-that-waited-and-was-killed-at-its-memory-limit.md) explains how the service now limits concurrent requests.

## Proposed checks for 1.0

For each candidate build, record the environment, failure injected, affected transactions, unresolved amounts and recovery time. These are proposed release criteria for the simulated bank.

| Exercise | What a passing run must show |
| --- | --- |
| Lose a bank reply and retry on a second instance. | Link each movement to its request and journal entries. Keep uncertain outcomes on hold until evidence arrives. |
| Swap the amounts of two transfers while preserving the total. | Identify both mismatches by transaction and recipient. A balanced total alone cannot catch this error. |
| Restore the system and replay messages. | Account for every committed movement once. Check applied event IDs, consumer group offsets and retained records in each Kafka partition before resuming. |
| Disconnect the proposed operator assistant. | Payments and manual review still work. When connected, the assistant can only read approved guidance. |


## Quick start

Use Docker with [about 10 GiB of memory](infra/docker/README.md#resources) and Python 3.

> [!WARNING]
> `make seed` deletes the local stack's PostgreSQL, Kafka and ClickHouse data before loading demo records. Skip it to preserve existing data.

```sh
make images
make up
make seed
make smoke
```

Open the [customer site](http://localhost:8090), the [admin console](http://localhost:8091), the [settlement site](http://localhost:8097) or the [demo shop](http://localhost:8098). Every host port binds to `127.0.0.1`, and [infra/docker/README.md](infra/docker/README.md) lists every address and the accounts to sign in with. `make down` stops the stack and keeps its volumes.

`make k8s-up` runs the same stack on a local kind cluster, see [deploy/README.md](deploy/README.md#local-cluster). [CONTRIBUTING.md](CONTRIBUTING.md) has every command.

## Explore the repository

| Topic | Documents |
| --- | --- |
| Architecture and its history | [docs/architecture/](docs/architecture/README.md), [decisions](docs/decisions/README.md), [the earlier Java repository at v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0) |
| Services and contracts | [services](docs/services.md), [API](docs/api-contract.md), [errors](docs/errors.md), [events](docs/events.md) |
| Reliability and operations | [flow states](docs/flow-states.md), [alerts](docs/alerts.md), [observability](docs/observability.md), [runbooks](docs/runbooks/README.md), [retrospectives](docs/retrospectives/README.md) |
| Infrastructure | [local stack](infra/docker/README.md), [Helm and GitOps](deploy/README.md), [Terraform](infra/terraform/README.md), [cluster state](docs/cluster-state.md) |
| Development | [CONTRIBUTING.md](CONTRIBUTING.md), [CLAUDE.md](CLAUDE.md), [CHANGELOG.md](CHANGELOG.md), [docs/README.md](docs/README.md) |

## Scope and limitations

Use synthetic data only. The simulated bank accepts almost every transfer. JayPay has no connection to a bank or card network. Recovery after the loss of a database volume remains untested. A service takes a call only from a service that proves its name, on Kubernetes with a token of the cluster and on Compose with a token of a local issuer whose key anyone with the Docker socket of the host can read. [docs/limitations.md](docs/limitations.md) has the full list, and [SECURITY.md](SECURITY.md) explains how to report a vulnerability.

## Product walkthrough

**Customer site: a wallet after a top-up**

![The wallet page of the customer site with a balance and a top-up form](docs/images/web-wallet.jpg)

**Admin console: the event flow of a remittance that money-service refused**

![The event flow page of the admin console with the steps of a failed remittance above the list of recent flows](docs/images/admin-event-flow.jpg)

**Merchant console: sales, refunds, fees and payouts of a period**

![The merchant console of the customer site with the sales, refunds, fees and payouts of a period](docs/images/web-merchant-console.jpg)

**Settlement site: payouts by status**

![The payouts page of the settlement site with a paid payout below the filter by status](docs/images/settlement-payouts.jpg)

## License

JayPay is released under the [MIT License](LICENSE). The crate [outlast](https://github.com/chrysaor/outlast), which the services depend on, is licensed under either the MIT license or the Apache License 2.0.
