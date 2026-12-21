<p align="center"><img src="docs/images/jaypay.svg" alt="JayPay" width="300"></p>

# JayPay

[![CI](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml?query=branch%3Adevelop)
[![Security](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml?query=branch%3Adevelop)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**A payment system in Rust, built to show financial correctness, recovery from failure and the platform that runs it.**

JayPay is a portfolio project that one maintainer develops with coding agents. Members top up wallets and send money, merchants take payments and refunds, operators follow every money flow, and settlement staff pay merchants out. No real money moves: the bank is a fake inside banking-service, and no bank or card network is connected.

[Architecture](#architecture) · [Evidence](#evidence) · [Quick start](#quick-start) · [Screenshots](#product-walkthrough)

## Engineering highlights

- **Money moves through one ledger.** money-service keeps a double-entry ledger that top-ups, payments, refunds, payouts and remittances post to, and compares its bank account each day with the closing balance of the bank statement. A change the ledger cannot post is voided by its caller and waits for a person, see [decision 0150](docs/decisions/archive/0.19.0/0150-a-caller-voids-a-change-the-ledger-cannot-post-and-stops-sending-it-again.md).
- **Every request can be sent again.** The routes that move money take an idempotency key or a request id, and a sweep finishes what a request left when its answer or its process was lost. The outbox, inbox, deadlines and sagas come from [outlast](https://github.com/chrysaor/outlast), a Rust crate on PostgreSQL developed alongside JayPay.
- **Two instances of each service are the baseline.** A sweep or a webhook sender takes its rows with `SKIP LOCKED`, and the failpoint tests stop a request or a sweep at each step and check that the next one finishes it once. [docs/testing.md](docs/testing.md) maps each fault to its test.
- **No state that nobody can follow.** Every state of every money flow names the row that holds it, what moves it on, the alert and the page that show it, and what a person does when it stops, in [docs/flow-states.md](docs/flow-states.md). Logs, traces and metrics of every service land in ClickHouse, Prometheus and Grafana.
- **One gate, written down.** `make verify` is the gate, and CI runs every step of it on every pull request. The [decision records](docs/decisions/README.md) say why each choice was made and the [retrospectives](docs/retrospectives/README.md) what went wrong and what changed.

## Architecture

### Current

Nine Rust services sit behind one gateway, eight of them with a PostgreSQL database of their own. They call each other over HTTP, and Kafka carries the steps of each money flow and the entries of the ledger to the services that read them. money-service holds the wallets, the ledger and the top-up saga; wallet-service is a frame that will take the saga over.

![JayPay today: six sites behind the gateway, the eight services it routes to with their PostgreSQL databases, Kafka, Keycloak, Vault, ClickHouse and the observability stack](docs/diagrams/overview.svg)

The picture shows the services the gateway routes to. wallet-service has no route yet, so it is not drawn.

[docs/system-reference.md](docs/system-reference.md) has the full picture with every service, port, call, topic and database, and [docs/services.md](docs/services.md) a profile of each service.

### Goal, not current

![JayPay goal: workflows send idempotent commands to one ledger, the ledger publishes its financial facts through its outbox to Kafka, independent readers follow them, and independent controls reconcile the ledger with bank statements](docs/images/goal-architecture.svg)

The ledger becomes the one boundary of strong consistency, and readers such as reconciliation, reports and webhooks follow its facts on their own. [The goal](docs/architecture/README.md#the-target-we-build-toward) and the eight views of [docs/architecture/](docs/architecture/README.md) say what exists, what is missing and what comes next, in English, Korean and Japanese.

## Evidence

- **Load.** On 2026-12-11 two local runs completed 299.98 top-ups a second when 300 were offered, with p99 of 0.103 s and 0.061 s and none failed or left open. That is one instance of each service on a laptop, with a caller that tries a refused request again. At 600 the stack did not follow. [docs/load.md](docs/load.md) has the method and the limits.
- **An incident and its fix.** A service that held every request that waited was killed at its memory limit. [The retrospective](docs/retrospectives/2026-12-11-a-service-held-every-request-that-waited-and-was-killed-at-its-memory-limit.md) explains the limit of requests at once that followed.
- **Faults.** [docs/testing.md](docs/testing.md) lists which fault each test covers, such as a lost answer, a repeated request or a database that stops, and what no test covers yet.

## Quick start

You need Docker with about 10 GiB of memory and Python 3, see [infra/docker/README.md](infra/docker/README.md#resources).

```sh
make images
make up
make seed
make smoke
```

`make seed` deletes the data of the stack before it fills it. Then open the [customer site](http://localhost:8090), the [admin console](http://localhost:8091), the [settlement site](http://localhost:8097) or the [demo shop](http://localhost:8098). Every host port binds to `127.0.0.1`, and [infra/docker/README.md](infra/docker/README.md) lists every address and the accounts to sign in with. `make down` stops the stack and keeps its volumes.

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

JayPay is not safe to run with real money or real users. The bank is a fake that accepts almost every transfer, JayPay takes no card, and no test covers the loss of a database volume. On Compose a service trusts a request from inside the Compose network without a token, while on Kubernetes a service takes a call only from a service that proves its name. [docs/limitations.md](docs/limitations.md) has the full list, and [SECURITY.md](SECURITY.md) explains how to report a vulnerability.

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
