<p align="center"><img src="docs/images/jaypay.svg" alt="JayPay" width="300"></p>

# JayPay

[![CI](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml?query=branch%3Adevelop)
[![Security](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml?query=branch%3Adevelop)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

JayPay builds what a payment service does, for a member, a merchant, an operator and the people who run settlement. It runs with no real money: the bank is a fake inside banking-service, and no bank or card network is connected.

| Who | What they can do |
| --- | --- |
| A member | Signs up, links a bank account, tops up a wallet, sends money to a member or a bank account, and pays a merchant on the customer site or through the checkout of a shop. See [Top-up](docs/flow-states.md#top-up-through-the-saga), [Remittance](docs/flow-states.md#remittance) and [Payment](docs/flow-states.md#payment) |
| A merchant | Takes payments on its own site with an API key, a checkout session and the SDK `@jaypay/checkout`, finds a payment by its order id, refunds all or part of a payment, gets a signed webhook for each refund, and reads its sales, fees, payouts, statement and reconciliation in the merchant console. See the [developer site](frontend/apps/developers/README.md), [Refund](docs/flow-states.md#refund) and [Webhook to a merchant](docs/flow-states.md#webhook-to-a-merchant) |
| An operator | Follows every money flow step by step in the admin console, closes a remittance or a payment that waits for review with a reason and its evidence, and needs a second person for an action on money above an amount. Alerts reach Slack and Discord. See [the admin console](frontend/apps/admin/README.md), [approval by amount](docs/runbooks/approval-by-amount.md) and [alerts](docs/alerts.md) |
| Settlement staff | Run settlement on a site of its own, with views that open by role and group: payouts, unpaid payments, the reconciliation of each merchant, the payout stop, refunds and their controls, approvals, reports and CSV exports. See [the runbooks](docs/runbooks/README.md) |

- Nine Rust services behind one gateway, eight of them with a PostgreSQL database of their own. A service proves its name to the service it calls on Kubernetes, and every flow of money is traced state by state in [docs/flow-states.md](docs/flow-states.md).
- Six React sites: the customer site with the merchant console, the admin console, the settlement site, a partner test site, a demo shop and the developer site.
- The outbox, the inbox, the deadlines and the sagas of the services come from the crate [outlast](https://github.com/chrysaor/outlast) on PostgreSQL.
- A Docker Compose stack and a local Kubernetes cluster that run the same workloads.
- On a cluster the API server checks every pod against three rules, see [Admission policy](deploy/README.md#admission-policy), and [docs/cluster-state.md](docs/cluster-state.md) says what each volume holds and what is lost with it.
- Logs, traces and metrics for every service, and one `make` gate that CI runs.

## What is worth a look

- **Money moves through one ledger.** money-service keeps a double-entry ledger that top-ups, payments, refunds, payouts and remittances post to, and compares its bank account each day with the closing balance of the bank statement. A change the ledger cannot post is voided by its caller and waits for a person, see [decision 0150](docs/decisions/0150-a-caller-voids-a-change-the-ledger-cannot-post-and-stops-sending-it-again.md).
- **No state that nobody can follow.** Every state of every money flow names the row that holds it, what moves it on, the alert and the page that show it, and what a person does when it stops, in [docs/flow-states.md](docs/flow-states.md). A person who closes one gives a reason and evidence, and an action on money above an amount needs a second person.
- **Every request can be sent again.** The routes that move money take an idempotency key or a request id, and a sweep finishes what a request left when its answer or its process was lost. The outbox, inbox, deadlines and sagas come from [outlast](https://github.com/chrysaor/outlast), on PostgreSQL and without a broker of their own.
- **Two instances of each service are the baseline.** A sweep or a webhook sender takes its rows with `SKIP LOCKED` and leaves the rows another instance holds, and the failpoint tests stop a request or a sweep at each step and check that the next one finishes it once, in `tests/failpoints.rs` of banking-service, money-service, payment-service and remittance-service.
- **One gate, written down.** `make verify` is the gate, and CI runs every step of it on every pull request. The [decision records](docs/decisions/README.md) say why each choice was made and the [retrospectives](docs/retrospectives/README.md) what went wrong and what changed so the checks catch it next time.

The backend is written in Rust. This repository continues https://github.com/chrysaor/JayPay, which is frozen at its release 0.9.0 and holds the decision records from before this one.

JayPay is not safe to run with real money or real users, see [Known limitations](#known-limitations).

![The wallet page of the customer site with a balance and a top-up form](docs/images/web-wallet.jpg)

![The event flow page of the admin console with the steps of a failed remittance above the list of recent flows](docs/images/admin-event-flow.jpg)

![The merchant console of the customer site with the sales, refunds, fees and payouts of a period](docs/images/web-merchant-console.jpg)

![The payouts page of the settlement site with a paid payout below the filter by status](docs/images/settlement-payouts.jpg)

The customer site after a top-up, the event flow of the admin console showing a remittance that money-service refused, the merchant console of a merchant with four payments, and the payouts of the settlement site.

## Quick start

You need Docker and Python 3.

| Docker gets | What runs |
| --- | --- |
| 10 GiB of memory | The stack of `make up` |
| 16 GiB of memory | The stack, and the local cluster of `make k8s-up` or the backend tests, which start PostgreSQL and Kafka in containers |
| 6 CPUs, 16 GiB of memory and 100 GiB of disk | What JayPay is developed on, colima on Apple Silicon |

The 31 containers of the stack have memory limits that add up to 7,360 MiB, which `make verify STEPS=docs` counts again from `infra/docker/compose.yaml`. The first two rows are that sum with room for Docker and a build, and neither was measured on a machine of that size.

Run these from the repository root:

```sh
make images
make up
make seed
make smoke
make down
```

| Command | What it does |
| --- | --- |
| `make images` | Builds the services, the sites and the gateway |
| `make up` | Writes `infra/docker/.env` with random secrets the first time and starts the stack |
| `make seed` | Deletes the data of the stack and fills it with the customers, the merchant and the payments of `scripts/stack/seed.json` |
| `make smoke` | Drives the stack end to end through both sites and exits non-zero on the first failure |
| `make traffic` | Drives every flow at the rates of `scripts/stack/traffic.json`, then checks the ledger, the merchants, the wallets and what is left over, and exits non-zero when one check fails |
| `make down` | Stops the stack and keeps its volumes |

Then open these. Every host port binds to `127.0.0.1`.

| What | Address |
| --- | --- |
| Customer site | http://localhost:8090 |
| Admin console | http://localhost:8091 |
| Partner test site | http://localhost:8094 |
| Settlement site | http://localhost:8097 |
| Demo shop | http://localhost:8098 |
| Developer site | http://localhost:8099 |
| Grafana | http://localhost:3030 |
| Keycloak admin console | http://localhost:8092 |

Sign in to the customer site with an address that `make seed` prints and `SEED_CUSTOMER_PASSWORD` from `infra/docker/.env`, or sign up. The admin console takes a staff account, `STAFF_<ROLE>_USERNAME` and `STAFF_<ROLE>_PASSWORD` in the same file, and the settlement site one of the settlement accounts, `STAFF_SETTLEMENT_<ROLE>_USERNAME` and `STAFF_SETTLEMENT_<ROLE>_PASSWORD`. [infra/docker/README.md](infra/docker/README.md) lists every address and key, what the seed holds and what the smoke test checks.

`make k8s-up`, `make k8s-smoke` and `make k8s-down` run the same stack on a local kind cluster, see [deploy/README.md](deploy/README.md#local-cluster).

## Architecture

The browser calls only its own site, and each site is a port of the gateway. The gateway checks the Keycloak token and forwards `/api/<service>/...` to the service. The services call each other over HTTP, and Kafka carries the steps of each money flow to the admin console.

![A browser opens one of the 6 sites of the gateway: the customer site on port 8090, the admin console on port 8091, the partner test site on port 8094, the settlement site on port 8097, the demo shop on port 8098, the developer site on port 8099. The gateway serves the pages, sends the sign-in to Keycloak, which holds the realms customer, staff, partner, checks the token and forwards the API calls to the 8 services: banking-service, membership-service, money-service, payment-service, remittance-service, event-flow-service, money-aggregation-service, money-query-service. 7 of them use a PostgreSQL database of their own, 3 write to Kafka and 2 read from it, and membership-service reads the email encryption key from Vault. A ClickHouse of its own copies payments, payouts and the ledger from PostgreSQL, and payment-service reads the reports of the settlement site from it. Every service sends logs and traces to the OpenTelemetry Collector, which stores them in ClickHouse, Prometheus scrapes the metrics and sends its alerts to Alertmanager, which delivers them to Slack and Discord, and Grafana shows all three.](docs/diagrams/overview.svg)

[docs/architecture/](docs/architecture/README.md) holds eight views of the system: system, data and events, DevOps, infrastructure, operations, security, quality and risks. Each says what exists, what is missing, where it goes and how it got here, in English, [Korean](docs/architecture/ko/README.md) and [Japanese](docs/architecture/ja/README.md). [docs/system-reference.md](docs/system-reference.md) has the request path of each site, the calls between services, messaging, storage and the components the stack runs.

## Services

| Service | Role | Host port |
| --- | --- | --- |
| [membership-service](docs/services.md#membership-service) | Members and their customer accounts in Keycloak | none |
| [banking-service](docs/services.md#banking-service) | Bank accounts and firm banking against a fake bank | none |
| [money-service](docs/services.md#money-service) | Wallet balances, top-ups through a saga and the double-entry ledger | none |
| [remittance-service](docs/services.md#remittance-service) | Sends money to a member or a bank account | none |
| [payment-service](docs/services.md#payment-service) | Payments to merchants and their settlement every 30 seconds | none |
| [money-aggregation-service](docs/services.md#money-aggregation-service) | Sums the wallet balances of one address | none |
| [money-query-service](docs/services.md#money-query-service) | Read model of top-ups per address | none |
| [event-flow-service](docs/services.md#event-flow-service) | Collects the steps of each money flow for the admin console | none |
| [wallet-service](docs/services.md#wallet-service) | Will own the top-up saga once it leaves money-service, a frame for now | none |
| [traffic-generator](docs/services.md#traffic-generator) | Keeps a few members topping up, sending and paying, so a quiet stack has data | none |
| [frontend-web](docs/services.md#frontend-web) | Customer site | none |
| [frontend-admin](docs/services.md#frontend-admin) | Admin console | none |
| [frontend-partner](docs/services.md#frontend-partner) | Partner test site, signs in with a JayPay account over OIDC or SAML | none |
| [frontend-settlement](docs/services.md#frontend-settlement) | Settlement site, payouts, reconciliation and the payout stop by role and group | none |
| [frontend-shop](docs/services.md#frontend-shop) | Demo shop, the site of a company outside JayPay that takes JayPay payments | none |
| [shop-server](docs/services.md#shop-server) | The server of the demo shop: holds its API key, opens a checkout session for each order and reads the result | none |
| [frontend-developers](docs/services.md#frontend-developers) | Developer site, the documentation a merchant takes payments with | none |
| [gateway](docs/services.md#gateway) | Envoy Gateway: routes, token checks and rate limits | 8090, 8091, 8094, 8097, 8098, 8099 |

[docs/services.md](docs/services.md) has a profile of each with its data, calls and configuration. The stack also runs Keycloak, PostgreSQL, Kafka, Vault and the observability components, which [docs/system-reference.md](docs/system-reference.md#components) lists with their versions.

## Observability

Every service writes JSON logs, sends traces over OpenTelemetry and serves metrics. ClickHouse stores the logs and traces, Prometheus the metrics, and the Grafana dashboards at http://localhost:3030 show all three. A log record carries the trace id of its request, so a trace leads to its logs. See [docs/observability.md](docs/observability.md).

## Development

| Command | What it does |
| --- | --- |
| `make build`, `make test` | Builds and tests the backend and the frontend |
| `make verify` | Runs the gate that CI runs. Docker must be running |
| `make e2e` | Gives the demo shop an API key, then drives the sites of the running stack in a browser, with a payment on the shop |
| `make` | Lists every target |

A change goes from `feature/<issue>-<name>` through a pull request into `develop`, and a release from `release/X.Y.Z` into `master`. One maintainer develops JayPay with coding agents that follow [CLAUDE.md](CLAUDE.md). [CONTRIBUTING.md](CONTRIBUTING.md) has every command, the layout of the repository, the steps for a change and a release, and how the agents work.

## Known limitations

JayPay is not safe to run with real money or real users. Among its limits:

- The bank is a fake inside banking-service that accepts almost every transfer, and no bank or card network is connected. JayPay takes no card.
- On Compose a service trusts a request that reaches its port from inside the Compose network without a token. On Kubernetes a service takes a call only from a service that proves its name.
- A customer cannot reset a forgotten password, and the email address of an account is not verified.
- No test covers the loss of a database volume or load at the limits of the pools, see [docs/testing.md](docs/testing.md).
- Vault, Kafka and Grafana of the local stack run without the protection a real deployment needs.

[docs/limitations.md](docs/limitations.md) has the full list. [SECURITY.md](SECURITY.md) explains how to report a vulnerability and lists the automated checks.

## Documents

| Document | What it answers |
| --- | --- |
| [docs/architecture/](docs/architecture/README.md) | Eight views of the architecture: what exists, how well it is shown, the target, the history by release and the next steps |
| [docs/system-reference.md](docs/system-reference.md) | The request path, the calls, messaging, storage, the components and what every service shares |
| [docs/services.md](docs/services.md) | A profile of each service and site: what it is responsible for, its data, calls and configuration, what it guarantees and what happens when something fails |
| [docs/api-contract.md](docs/api-contract.md) | Every HTTP endpoint, with the fields of its requests and responses |
| [docs/errors.md](docs/errors.md) | Every error code: its status, what it means and what the caller does |
| [docs/testing.md](docs/testing.md) | Which fault each test covers, and what no test covers yet |
| [docs/observability.md](docs/observability.md) | Logs, traces and metrics: what a service writes, how the stack collects it and how to raise a log level |
| [docs/runbooks/](docs/runbooks/README.md) | What an operator does: settlement, the payout stop, the reconciliation of each merchant, the refund controls and the approval by amount |
| [docs/traffic.md](docs/traffic.md) | The traffic generator, and `make traffic` with its check of the money |
| [docs/load.md](docs/load.md) | `make load`, and how many top-ups, payments and remittances a second the stack completes |
| [docs/events.md](docs/events.md) | The envelope of an event, the events, and what a producer may change |
| [docs/limitations.md](docs/limitations.md) | What JayPay does not do or protect |
| [docs/change-records.md](docs/change-records.md) | Every route that changes data, whether it records who made the change, and why not when it does not |
| [docs/alerts.md](docs/alerts.md) | Every alert: its severity, what it means and what to do, and how Alertmanager delivers it to Slack and Discord |
| [docs/flow-states.md](docs/flow-states.md) | Every state of every money flow: which row holds it, what moves it on, which alert and page show it, and what is missing |
| [docs/cluster-state.md](docs/cluster-state.md) | Every volume of the cluster: what is in it, what is lost with it, whether it can be built again and what protects it |
| [docs/decisions/](docs/decisions/README.md), [docs/retrospectives/](docs/retrospectives/README.md) | Why things are the way they are, and what went wrong |
| [infra/docker/README.md](infra/docker/README.md) | The Compose stack: addresses, staff accounts, environment keys |
| [deploy/README.md](deploy/README.md) | The Helm charts, the gateway, the network policy, the local cluster and GitOps |
| [infra/terraform/README.md](infra/terraform/README.md) | The Terraform modules, the state bucket and their checks |
| [CONTRIBUTING.md](CONTRIBUTING.md), [CLAUDE.md](CLAUDE.md) | Commands, branches, the steps for a change and a release, and the rules that coding agents follow |
| [CHANGELOG.md](CHANGELOG.md) | What each release changed |
| [SECURITY.md](SECURITY.md) | How to report a vulnerability, and the automated checks |
| [The earlier repository at v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0) | The decisions and retrospectives from before this repository, under `docs/` |

## License

JayPay is released under the [MIT License](LICENSE). The crate [outlast](https://github.com/chrysaor/outlast), which the services depend on, is licensed under either the MIT license or the Apache License 2.0.
