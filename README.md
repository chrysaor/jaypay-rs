# JayPay

[![CI](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/ci.yml?query=branch%3Adevelop)
[![Security](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml/badge.svg?branch=develop)](https://github.com/chrysaor/jaypay-rs/actions/workflows/security.yml?query=branch%3Adevelop)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

This is the Rust version of JayPay. The Java version is frozen at 0.9.0 in https://github.com/chrysaor/JayPay. [From Java to Rust](docs/java-to-rust.md) says why the backend moved and compares the images, the memory and the start time of both.

JayPay is a study project for a wallet-based payment service: members sign up, register a bank account, top up a wallet, send money and pay merchants, and a batch job settles the payments. Around the services it ships two React sites and a partner test site behind one gateway, a Docker Compose stack and a local Kubernetes cluster that run the same workloads, logs, traces and metrics for every service, and one `make` gate that CI runs.

This repository rewrote the backend in Rust, one service at a time, and every service of the stack now runs the image that this repository builds from `backend/services`. [infra/docker/service-images.yaml](infra/docker/service-images.yaml) names the image of every service. The frontend, the Keycloak realms, the Compose stack, the Helm charts and the smoke and end-to-end tests come from the Java version, and the smoke and end-to-end tests are the bar that every Rust service has to pass. The stack runs neither Axon Server nor DynamoDB Local, see decision [0015](docs/decisions/0015-the-stack-runs-every-service-from-the-rust-images.md). A Rust service with a database takes over the tables that the Java version left and leaves them so that the Java image still runs on them. The plan is in [chrysaor/JayPay#325](https://github.com/chrysaor/JayPay/issues/325).

JayPay is not safe to run with real money or real users, see [Known limitations](#known-limitations).

![The wallet page of the customer site with a balance and a top-up form](docs/images/web-wallet.jpg)

![The event flow page of the admin console with the steps of a failed remittance above the list of recent flows](docs/images/admin-event-flow.jpg)

The customer site after a top-up, and the event flow of the admin console showing a remittance that money-service refused.

## Contents

- [Quick start](#quick-start)
- [Architecture](#architecture)
- [Services](#services)
- [Observability](#observability)
- [Development](#development)
- [How it is built](#how-it-is-built)
- [Known limitations](#known-limitations)
- [Documents](#documents)

## Quick start

You need Docker and Python 3. Building and testing the backend needs rustup, which installs the toolchain that `backend/rust-toolchain.toml` pins. Node 24 or newer is needed only to build and test the frontend outside Docker. Run these from the repository root:

```sh
make images
make up
make seed
make smoke
make down
```

| Command | What it does |
| --- | --- |
| `make images` | Builds the eight services, the three sites and the gateway |
| `make up` | Writes `infra/docker/.env` with random secrets the first time, starts the Compose project `jaypay` and waits until every container is healthy |
| `make seed` | Stops the stack, deletes its databases and the Kafka log, starts it again and fills it with the customers, the merchant, the bank accounts, the top-ups, the remittances and the payments of `scripts/seed.json`, through the customer site. The operator account of `infra/docker/.env` makes the merchant corporate through the admin console. Everything else that the stack held is gone. It prints every address it seeds with its balance |
| `make smoke` | Drives the stack end to end through both sites: sign-up, bank account, top-ups through the saga, a payment, the staff roles, and the logs, traces and metrics. It prints the cause and exits non-zero on the first failure |
| `make down` | Stops the stack and keeps its volumes |

Then open these. Every host port binds to `127.0.0.1`.

| What | Address |
| --- | --- |
| Customer site | http://localhost:8090 |
| Admin console | http://localhost:8091 |
| Partner test site, signs in with a JayPay account over OIDC or SAML | http://localhost:8094 |
| Grafana, view without a login | http://localhost:3030 |
| Keycloak admin console, user `admin` | http://localhost:8092 |

The admin console asks for a staff account. The first `make up` creates an admin, an operator and a viewer in the Keycloak realm `staff` from `STAFF_<ROLE>_USERNAME` and `STAFF_<ROLE>_PASSWORD` in `infra/docker/.env`. The customer site asks for a customer account. Sign in with an address that `make seed` prints and `SEED_CUSTOMER_PASSWORD` from `infra/docker/.env`, or sign up. [infra/docker/README.md](infra/docker/README.md) lists every other address, every key of that file, what the seed holds and what the smoke test checks step by step.

`make k8s-up`, `make k8s-smoke` and `make k8s-down` run the same stack on a local kind cluster that Argo CD syncs from `deploy/envs/development`. They also need kind and kubectl, see [deploy/README.md](deploy/README.md#local-cluster).

## Architecture

- Eight services. Each has a host port, serves HTTP endpoints and uses its own PostgreSQL database, and payment-service also settles the paid payments every 30 seconds.
- Three nginx containers serve the customer site, the admin console and the partner test site.
- One gateway, Envoy Gateway, is the entry of the sites and forwards `/api/<service>/...` to the services.
- Keycloak signs staff in for the admin console and customers in for the customer site and the partner test site.

### Request path

The browser calls only its own site, and each site is a port of the gateway: 8090 for the customer site, 8091 for the admin console and 8094 for the partner test site.

- The gateway strips `/api/<service>` and forwards the rest of the path to that service, for the methods and paths in the route table of the site. A path without a route gets the 404 of the site.
- For the customer site it checks the customer's Keycloak token on every route but the sign-up, answers 401 without a valid one, and tells the service which member signed in. It also passes the sign-in pages of the Keycloak realm `customer`.
- For the admin console it first checks the Keycloak token: it answers 401 without a valid token and 403 when the role is not enough. It also passes the sign-in pages of the Keycloak realm `staff`, so the browser and the tokens see one origin.
- For the partner test site it passes the sign-in pages of the Keycloak realm `partner` and forwards no API route.
- In the cluster it limits how many requests one address may send to the customer API.
- payment-service starts the requests of the settlement on its own.

![The gateway serves the customer site from frontend-web on port 8090, passes the sign-in of the realm customer to Keycloak, checks the customer token against the realm keys on every route but the sign-up, and forwards the API routes of its screens to banking-service, membership-service, money-service, payment-service, remittance-service. On port 8091 it serves the admin console from frontend-admin, passes the sign-in of the realm staff to Keycloak, checks the staff token and the role of every call against the realm keys, and then forwards to banking-service, event-flow-service, membership-service, money-aggregation-service, money-query-service, money-service, payment-service, remittance-service. On port 8094 it serves the partner test site from frontend-partner and passes the sign-in of the realm partner to Keycloak.](docs/diagrams/request-path.svg)

The services then call each other over HTTP. Each row is a caller, each column the service it calls, and each cell what the caller asks for.

![The calls between services: six callers and the three services they call, with the purpose of every call.](docs/diagrams/service-calls.svg)

[docs/api-contract.md](docs/api-contract.md) lists every endpoint of the Java version 0.9.0 with the fields and types of its query, request body and response body. A Rust service answers the same endpoints the same way.

### Messaging and storage

Kafka carries a record for each step of a saga top-up, a remittance, a payment and its settlement, which the admin console shows as the event flow, and a record for each credited top-up, which money-query-service adds to the total of its address.

![money-service, payment-service and remittance-service write one record for each flow step to jaypay.flow.events, which event-flow-service reads. money-service writes one record for each credited top-up to jaypay.wallet.recharged, which money-query-service reads.](docs/diagrams/kafka.svg)

money-service runs the top-up saga on the durably crates in its own database and calls membership-service and banking-service over HTTP for its steps.

![Seven services each use their own PostgreSQL database, and membership-service reads the email encryption key from Vault.](docs/diagrams/storage.svg)

`make diagrams` draws these four pictures from `deploy/envs/development/network-policy/calls.yaml`, `infra/docker/compose.yaml`, `infra/docker/service-images.yaml` and the Kafka producers and consumers that `scripts/check-docs.py` finds in the code of the services, and `make verify` fails when a committed picture differs from what the script draws. [docs/services.md](docs/services.md#money-service) walks through the saga top-up step by step.

## Services

Every service and site has a section in [docs/services.md](docs/services.md) with what it does, its endpoints, data, calls, messaging, memory limit and configuration keys. The flow topic is `jaypay.flow.events`, and the topic of credited top-ups is `jaypay.wallet.recharged`.

| Service | Role | Host port | Storage | Messaging |
| --- | --- | --- | --- | --- |
| [membership-service](docs/services.md#membership-service) | Sign up, look members up by id or address, edit members, and create the customer accounts in Keycloak | none | PostgreSQL `membership`, Vault for the key that encrypts member email | none |
| [banking-service](docs/services.md#banking-service) | Register bank accounts and run firm banking requests against a fake bank | none | PostgreSQL `banking` | none |
| [money-service](docs/services.md#money-service) | Wallet balances and top-ups, synchronous or through the saga, and the double-entry ledger | none | PostgreSQL `money` | Writes the flow topic and `jaypay.wallet.recharged` |
| [remittance-service](docs/services.md#remittance-service) | Send money to a member or a bank account through money-service and banking-service | none | PostgreSQL `remittance` | Writes the flow topic |
| [payment-service](docs/services.md#payment-service) | Take payments from wallets to corporate merchants at a server-set fee, and every 30 seconds pay each paid payment's payout through firm banking once and mark it settled | none | PostgreSQL `payment` | Writes the flow topic |
| [money-aggregation-service](docs/services.md#money-aggregation-service) | Sum the wallet balances of the members at one address | none | none | none |
| [money-query-service](docs/services.md#money-query-service) | Read model of saga top-ups per address, read over HTTP | none | PostgreSQL `money_query` | Kafka `jaypay.wallet.recharged` in |
| [event-flow-service](docs/services.md#event-flow-service) | Collects the steps of each saga top-up and serves the flows and their timelines to the admin console | none | PostgreSQL `event_flow` | Kafka `jaypay.flow.events` in |
| [frontend-web](docs/services.md#frontend-web) | Customer site: nginx serves the React app | none | The session in the browser | none |
| [frontend-admin](docs/services.md#frontend-admin) | Admin console: nginx serves the React app | none | The staff tokens in the tab's memory | none |
| [frontend-partner](docs/services.md#frontend-partner) | Partner test site: nginx serves the React app that signs in with a JayPay account over OIDC or SAML | none | The tokens in the tab's memory | none |
| [gateway](docs/services.md#gateway) | Envoy Gateway: the entry of the sites. Routes, the customer token check, the staff token check and the role of each admin route, and the rate limits of the customer API in the cluster | 8090, 8091, 8094 | none | none |

Inside Compose every service listens on port 8080 and is reached by its service name, for example `http://membership-service:8080`. Every service serves health and metrics on the management port 9080, which no host port publishes.

The stack also runs components that this repository does not build. Keycloak holds the credentials and issues the tokens of customers, staff and partners. membership-service owns the member data and creates the customer account in Keycloak at sign-up, so it never signs anyone in.

| Component | Role | Used by |
| --- | --- | --- |
| Keycloak | Sign-in, credentials and tokens for the realms `customer`, `staff` and `partner` | The gateway checks its tokens, the three sites send the browser to it, membership-service creates customer accounts in it |
| keycloak-config | Applies the realm configuration at start and exits | Keycloak |
| PostgreSQL | One database for each service that stores data, and one for Keycloak | Every service but money-aggregation-service, and Keycloak |
| Kafka | The flow topic and `jaypay.wallet.recharged` | money-service, remittance-service and payment-service write, money-query-service and event-flow-service read |
| kafka-ui | Shows the topics and their records | People |
| Vault | Holds the key that seals member emails | membership-service |
| OpenTelemetry Collector | Receives the traces and reads the logs of every container | Every service |
| ClickHouse | Stores logs and traces | The Collector writes, Grafana reads |
| Prometheus | Scrapes and stores the metrics | Grafana reads |
| Grafana | Dashboards for logs, traces and metrics | People |
| gateway-certificates | Writes the certificates of the gateway at start and exits | The gateway |

| Area | Versions | Pinned in |
| --- | --- | --- |
| Backend | Rust 1.100.0 | `backend/rust-toolchain.toml`, with the crate versions in `backend/Cargo.lock` |
| Frontend | React 19, Vite 8 | the `package.json` files under `frontend/` |
| Containers | Kafka, PostgreSQL, Keycloak and the others, by digest | `infra/docker/compose.yaml` |

## Observability

Every service sends its traces to the OpenTelemetry Collector over OTLP HTTP, which writes them to ClickHouse. It writes its logs to stdout as JSON lines, and the Collector reads them from the container log files with its `file_log` receiver and writes them to ClickHouse too. Prometheus scrapes the metrics every 10 seconds. Grafana reads both stores. [docs/services.md](docs/services.md#logs-traces-and-metrics) describes the logs, traces and metrics of a service.

| Signal | Source | Store | Where to look |
| --- | --- | --- | --- |
| Logs | The stdout of each service, read by the `file_log` receiver of the Collector | ClickHouse `otel.otel_logs`, kept 72 hours | Grafana dashboard **JayPay logs**, filtered by environment, service, text or trace id |
| Traces | `tracing` with OpenTelemetry across HTTP and Kafka | ClickHouse `otel.otel_traces`, kept 72 hours | Grafana dashboard **JayPay traces**, with the waterfall of one trace and its logs |
| Metrics | `/metrics` on the management port 9080 | Prometheus, kept 3 days | Grafana dashboard **JayPay service overview**, the Grafana home page |

Each log record carries the trace id and span id of the request that wrote it, so a trace leads to its logs.

## Development

Every command runs from the repository root. Run `make` to list all of them.

| Command | What it does |
| --- | --- |
| `make build`, `make test` | Builds and tests the Cargo workspace in `backend/` and the frontend |
| `make verify` | Runs the gate that CI runs: `changelog migrations docs english env scripts terraform actionlint charts dependencies frontend backend`. `make verify STEPS="docs backend"` runs only the named steps |
| `make verify-selftest` | Plants errors and proves that the gate fails on each of them |
| `make e2e` | Drives the three sites of the running stack in a browser |
| `make coverage` | Prints the line coverage of the frontend tests |
| `make scan`, `make scan-images` | Runs the Trivy and gitleaks scans, or the Trivy image scan of the images this repository builds |
| `make lock` | Refreshes `backend/Cargo.lock` and `frontend/package-lock.json` after a version change |
| `make diagrams` | Regenerates `docs/diagrams/*.svg` after a change to the calls, `compose.yaml` or `service-images.yaml` |
| `make release-branch VERSION=X.Y.Z` | Cuts `release/X.Y.Z` from `origin/develop` |

Docker must be running for `make verify`. The terraform, actionlint, Helm, kubeconform, Trivy and gitleaks checks run from images pinned by digest, and cargo-deny from a release archive pinned by SHA-256 in a pinned Rust image, so you install none of them.

| Path | What it holds |
| --- | --- |
| `backend/` | Cargo workspace: the Rust services and the crates they share, on the toolchain of `rust-toolchain.toml`. It holds the eight services in `services/` and the crate every service shares, `libs/common`. The `libs/durably-*` crates are an outbox, an inbox, deadlines and sagas on PostgreSQL, which money-service runs its top-up saga on, see [backend/libs/durably/README.md](backend/libs/durably/README.md) |
| `frontend/` | npm workspace with the three sites and their shared packages, see [frontend/README.md](frontend/README.md) |
| `infra/docker/` | `compose.yaml`, `service-images.yaml` and the configuration of every container, see [infra/docker/README.md](infra/docker/README.md) |
| `infra/terraform/` | The Terraform root of the AWS account, which holds no resource yet, see [infra/terraform/README.md](infra/terraform/README.md) |
| `deploy/` | Helm charts and the values of every workload per environment, see [deploy/README.md](deploy/README.md) |
| `scripts/` | The scripts behind the `make` targets and the checks that `make verify` runs |
| `docs/` | The documents listed [below](#documents) |

`master` holds released code and `develop` is the integration branch. A change goes from `feature/<issue>-<name>` through a pull request into `develop`, a release from `release/X.Y.Z` through a pull request into `master` and the tag `vX.Y.Z`, which publishes the images this repository builds to `ghcr.io/chrysaor/jaypay-rs-<name>` and creates the GitHub Release. [CONTRIBUTING.md](CONTRIBUTING.md) has the branch table, the steps for a change, the release steps and the hotfix flow.

## How it is built

One maintainer develops JayPay with coding agents. The agents follow the rules in [CLAUDE.md](CLAUDE.md), and the maintainer decides what to build, answers the open decisions and confirms every release.

- Every change starts from an issue. An agent branches from `develop`, writes the failing test first, and opens a pull request that names the issue.
- `make verify` is the one gate. Agents run it before they report work as done, and CI runs the same target on every pull request.
- On every push to `develop` and to a release branch, CI also starts the Compose stack and runs `make smoke`, and `release.yml` publishes images only after that smoke passed.
- An agent merges its pull request into `develop` once CI passes. Merging into `master` and tagging a release need the maintainer's confirmation every time.
- A pull request that makes a decision adds a record to `docs/decisions/`, and a bug that reached `develop` or took more than one attempt gets a retrospective in `docs/retrospectives/`. The records of the Java version are in its [decisions](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md) and [retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md).

## Known limitations

JayPay is a study project and is not safe to run with real money or real users. The limits below are those of the services that the stack runs.

**Customers**

- A top-up through the customer site withdraws from the linked bank account, and that bank is a fake inside banking-service that accepts every transfer except one from or to an account number that ends in `-refused`.
- A customer cannot reset a forgotten password, and the email address of an account is not verified.
- The gateway admits a customer token without a member id, and only the services refuse it. The sign-in pages count their own 300 requests a minute per address, apart from the API ([chrysaor/JayPay#255](https://github.com/chrysaor/JayPay/issues/255)).
- A service port that is reached directly, not through the gateway, trusts the request without a token ([chrysaor/JayPay#100](https://github.com/chrysaor/JayPay/issues/100)).

**Services trust the machine and the network**

- Compose publishes no service port on the host, so a request without the customer site mark reaches a service only from a container in the Compose network. A service still checks no caller; the Rust version designs that check ([chrysaor/JayPay#325](https://github.com/chrysaor/JayPay/issues/325)).
- Health and metrics answer only on the management port 9080, which no host port publishes, but any container in the Compose network reaches it.

**Staff sign-in**

- Keycloak offers an authenticator app to every staff account but does not require one.
- Disabling a staff account in Keycloak stops its next sign-in at once, but an access token it already holds keeps working for up to 3 minutes.
- The local stack runs Keycloak over plain HTTP.

**Bank and settlement**

- The fake bank in banking-service accepts every account and every transfer to an account number that does not end in `-refused`, and forgets its answers when it restarts. A real bank has to deduplicate a transfer by its request id for a repeated request to stay safe.
- A bank transfer, a bank remittance or a payout that the bank does not answer waits until the same request is sent again or the next settlement run. Nothing retries a remittance in the background.
- A payout the bank refuses keeps its payment unsettled until the merchant registers another account, and the next settlement run then pays it to that account.

**Local dependencies**

- Vault runs in dev mode: it keeps the key in memory, unsealed, and writes it again from `ENCRYPTION_KEY` at every start, and its root token sits in `infra/docker/.env`.
- Grafana lets anyone on the machine view dashboards and query ClickHouse and Prometheus through them without a login.
- Kafka takes any client on its loopback port without credentials.

[SECURITY.md](SECURITY.md) explains how to report a vulnerability and lists the CodeQL, Trivy, gitleaks and Dependabot checks and when each one runs. [chrysaor/JayPay#53](https://github.com/chrysaor/JayPay/issues/53) tracks the endpoints and fixes that the two sites still need.

## Documents

| Document | What it answers |
| --- | --- |
| [docs/services.md](docs/services.md) | What each service and site does, with its endpoints, data, calls and configuration |
| [docs/api-contract.md](docs/api-contract.md) | Every HTTP endpoint, with the fields of its requests and responses |
| [infra/docker/README.md](infra/docker/README.md) | The Compose stack: addresses, staff accounts, environment keys |
| [deploy/README.md](deploy/README.md) | The Helm charts, the gateway, the network policy, the local cluster and GitOps |
| [infra/terraform/README.md](infra/terraform/README.md) | The Terraform root of the AWS account and its checks |
| [CONTRIBUTING.md](CONTRIBUTING.md), [CLAUDE.md](CLAUDE.md) | Branches, the steps for a change and a release, and the rules that coding agents follow |
| [CHANGELOG.md](CHANGELOG.md) | What each release changed |
| [SECURITY.md](SECURITY.md) | How to report a vulnerability, and the automated checks |
| The Java version at [v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0) | Its [architecture](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/architecture.md), [components](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/components.md), [news](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/news.md), [decisions](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md), [retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md), [scorecard](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/scorecard.md), [test audit](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/test-audit.md) and the [documents from before its rebuild](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/legacy/README.md) |

## License

JayPay is released under the [MIT License](LICENSE). The durably crates in `backend/libs` are licensed under either the MIT license or the Apache License 2.0, as the `LICENSE-MIT` and `LICENSE-APACHE` files in each crate say.
