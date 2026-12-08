# Architecture

How the workloads of JayPay fit together: the request path, the calls between services, messaging, storage, the components the stack runs and how a service is observed. [services.md](services.md) describes each service and site on its own.

- Eight services. Each has a host port, serves HTTP endpoints and uses its own PostgreSQL database, and payment-service also settles the paid payments every 30 seconds.
- Four nginx containers serve the customer site, the admin console, the partner test site and the settlement site.
- One gateway, Envoy Gateway, is the entry of the sites and forwards `/api/<service>/...` to the services.
- Keycloak signs staff in for the admin console and the settlement site and customers in for the customer site and the partner test site.

## Request path

The browser calls only its own site, and each site is a port of the gateway: 8090 for the customer site, 8091 for the admin console, 8094 for the partner test site, 8097 for the settlement site, 8098 for the demo shop and 8099 for the developer site. The demo shop and the developer site have no sign-in, and the gateway forwards none of their requests to a JayPay service: `/api/` of the demo shop goes to shop-server, the server of the shop, which opens and reads checkout sessions on port 8090 with its API key, as the server of a company outside JayPay does.

- The gateway strips `/api/<service>` and forwards the rest of the path to that service, for the methods and paths in the route table of the site. A path without a route gets the 404 of the site.
- For the customer site it checks the customer's Keycloak token on every route but the sign-up, answers 401 without a valid one, and tells the service which member signed in. It also passes the sign-in pages of the Keycloak realm `customer`.
- For the admin console it first checks the Keycloak token: it answers 401 without a valid token and 403 when the role is not enough. It also passes the sign-in pages of the Keycloak realm `staff`, so the browser and the tokens see one origin.
- For the partner test site it passes the sign-in pages of the Keycloak realm `partner` and forwards no API route.
- For the settlement site it checks the staff token of the client `jaypay-settlement-site` and forwards a route to payment-service only when the role of the token and one of its groups open the view of the route. It answers 401 without a valid token and 403 otherwise, and passes the sign-in pages of the Keycloak realm `staff`.
- In the cluster it limits how many requests one address may send to the customer API.
- payment-service starts the requests of the settlement on its own.

![The gateway serves the customer site from frontend-web on port 8090, passes the sign-in of the realm customer to Keycloak, checks the customer token against the realm keys on every route but the sign-up, and forwards the API routes of its screens to banking-service, membership-service, money-service, payment-service, remittance-service. On port 8091 it serves the admin console from frontend-admin, passes the sign-in of the realm staff to Keycloak, checks the staff token and the role of every call against the realm keys, and then forwards to banking-service, event-flow-service, membership-service, money-aggregation-service, money-query-service, money-service, payment-service, remittance-service. On port 8094 it serves the partner test site from frontend-partner and passes the sign-in of the realm partner to Keycloak. On port 8097 it serves the settlement site from frontend-settlement, passes the sign-in of the realm staff to Keycloak, checks the staff token, its role and its groups for the view of every call, and then forwards to payment-service. On port 8098 it serves the demo shop from frontend-shop and forwards /api/ to shop-server, which stands for the server of a company outside JayPay: it opens and reads checkout sessions on port 8090 with its API key. On port 8099 it serves the developer site from frontend-developers. Neither of the two has a sign-in.](diagrams/request-path.svg)

The services then call each other over HTTP. Each row is a caller, each column the service it calls, and each cell what the caller asks for.

![The calls between services: six callers and the three services they call, with the purpose of every call.](diagrams/service-calls.svg)

[docs/api-contract.md](api-contract.md) lists every endpoint of the Java version 0.9.0 with the fields and types of its query, request body and response body. A Rust service answers the same endpoints the same way.

## Messaging and storage

Kafka carries a record for each step of a saga top-up, a remittance, a payment and its settlement, which the admin console shows as the event flow, and a record for each credited top-up, which money-query-service adds to the total of its address.

![money-service, payment-service and remittance-service write one record for each flow step to jaypay.flow.events, which event-flow-service reads. money-service writes one record for each credited top-up to jaypay.wallet.recharged, which money-query-service reads.](diagrams/kafka.svg)

money-service runs the top-up saga on the crate durably in its own database and calls membership-service and banking-service over HTTP for its steps.

![Seven services each use their own PostgreSQL database, and membership-service reads the email encryption key from Vault.](diagrams/storage.svg)

`make diagrams` draws these four pictures from `deploy/envs/local/network-policy/calls.yaml`, `infra/docker/compose.yaml`, `infra/docker/service-images.yaml` and the Kafka producers and consumers that `scripts/verify/check-docs.py` finds in the code of the services, and `make verify` fails when a committed picture differs from what the script draws. [docs/services.md](services.md#money-service) walks through the saga top-up step by step.

## Services and components

Every service and site has a section in [services.md](services.md) with what it does, its endpoints, data, calls, messaging, memory limit and configuration keys. The flow topic is `jaypay.flow.events`, and the topic of credited top-ups is `jaypay.wallet.recharged`.

| Service | Role | Host port | Storage | Messaging |
| --- | --- | --- | --- | --- |
| [membership-service](services.md#membership-service) | Sign up, look members up by id or address, edit members, and create the customer accounts in Keycloak | none | PostgreSQL `membership`, Vault for the key that encrypts member email | none |
| [banking-service](services.md#banking-service) | Register bank accounts and run firm banking requests against a fake bank | none | PostgreSQL `banking` | none |
| [money-service](services.md#money-service) | Wallet balances and top-ups, synchronous or through the saga, and the double-entry ledger | none | PostgreSQL `money` | Writes the flow topic and `jaypay.wallet.recharged` |
| [remittance-service](services.md#remittance-service) | Send money to a member or a bank account through money-service and banking-service | none | PostgreSQL `remittance` | Writes the flow topic |
| [payment-service](services.md#payment-service) | Take payments from wallets to corporate merchants at a server-set fee, and every 30 seconds pay each paid payment's payout through firm banking once and mark it settled | none | PostgreSQL `payment` | Writes the flow topic |
| [money-aggregation-service](services.md#money-aggregation-service) | Sum the wallet balances of the members at one address | none | none | none |
| [money-query-service](services.md#money-query-service) | Read model of saga top-ups per address, read over HTTP | none | PostgreSQL `money_query` | Kafka `jaypay.wallet.recharged` in |
| [event-flow-service](services.md#event-flow-service) | Collects the steps of each saga top-up and serves the flows and their timelines to the admin console | none | PostgreSQL `event_flow` | Kafka `jaypay.flow.events` in |
| [traffic-generator](services.md#traffic-generator) | Sign in as members of its own and keep making top-ups, remittances and payments through the gateway | none | none | none |
| [frontend-web](services.md#frontend-web) | Customer site: nginx serves the React app | none | The session in the browser | none |
| [frontend-admin](services.md#frontend-admin) | Admin console: nginx serves the React app | none | The staff tokens in the tab's memory | none |
| [frontend-partner](services.md#frontend-partner) | Partner test site: nginx serves the React app that signs in with a JayPay account over OIDC or SAML | none | The tokens in the tab's memory | none |
| [frontend-settlement](services.md#frontend-settlement) | Settlement site: nginx serves the React app of payouts, reconciliation and the payout stop, whose views open by role and group | none | The staff tokens in the tab's memory | none |
| [frontend-shop](services.md#frontend-shop) | Demo shop: nginx serves the React app of a shop that takes JayPay payments | none | The basket in the memory of the page | none |
| [shop-server](services.md#shop-server) | The server of the demo shop: holds the API key of the shop, opens a checkout session for each order and completes the order after it read the paid session | none | The orders in its memory | none |
| [frontend-developers](services.md#frontend-developers) | Developer site: nginx serves the documentation of the checkout sessions, the API keys, the webhooks and the SDK | none | none | none |
| [gateway](services.md#gateway) | Envoy Gateway: the entry of the sites. Routes, the customer token check, the staff token check and the role of each admin route, the role and the groups of each settlement route, and the rate limits of the customer API in the cluster | 8090, 8091, 8094, 8097, 8098, 8099 | none | none |

Inside Compose every service listens on port 8080 and is reached by its service name, for example `http://membership-service:8080`. Every service serves health and metrics on the management port 9080, which no host port publishes.

The stack also runs components that this repository does not build. Keycloak holds the credentials and issues the tokens of customers, staff and partners. membership-service owns the member data and creates the customer account in Keycloak at sign-up, so it never signs anyone in.

| Component | Role | Used by |
| --- | --- | --- |
| Keycloak | Sign-in, credentials and tokens for the realms `customer`, `staff` and `partner` | The gateway checks its tokens, the four sites with a sign-in send the browser to it, membership-service creates customer accounts in it |
| keycloak-config | Applies the realm configuration at start and exits | Keycloak |
| PostgreSQL | One database for each service that stores data, and one for Keycloak | Every service but money-aggregation-service, and Keycloak |
| Kafka | The flow topic and `jaypay.wallet.recharged` | money-service, remittance-service and payment-service write, money-query-service and event-flow-service read |
| kafka-ui | Shows the topics and their records | People |
| Vault | Holds the key that seals member emails | membership-service |
| OpenTelemetry Collector | Receives the traces and reads the logs of the services and of the dependency components | Every service |
| ClickHouse | Stores logs and traces | The Collector writes, Grafana reads |
| settlement-clickhouse | A second ClickHouse that copies payments, payouts and the ledger from PostgreSQL every minute for the reports of the settlement site. It holds no log and no trace, and no account of Grafana | payment-service reads |
| Prometheus | Scrapes and stores the metrics and evaluates the alert rules | Grafana reads |
| Alertmanager | Groups the alerts of Prometheus and delivers them to Slack and Discord by severity, see [alerts.md](alerts.md) | Prometheus sends, Grafana reads |
| Grafana | Dashboards for logs, traces and metrics | People |
| gateway-certificates | Writes the certificates of the gateway at start and exits | The gateway |

| Area | Versions | Pinned in |
| --- | --- | --- |
| Backend | Rust 1.100.0 | `backend/rust-toolchain.toml`, with the crate versions in `backend/Cargo.lock` |
| Frontend | React 19, Vite 8 | the `package.json` files under `frontend/` |
| Containers | Kafka, PostgreSQL, Keycloak and the others, by digest | `infra/docker/compose.yaml` |

## Observability

Every service sends its traces to the OpenTelemetry Collector over OTLP HTTP, which writes them to ClickHouse. It writes its logs to stdout as JSON lines, and the Collector reads them from the container log files with its `file_log` receiver and writes them to ClickHouse too. Prometheus scrapes the metrics every 10 seconds. Grafana reads both stores. [services.md](services.md#logs-traces-and-metrics) describes the logs, traces and metrics of a service.

| Signal | Source | Store | Where to look |
| --- | --- | --- | --- |
| Logs | The stdout of each service and of the dependency components, read by the `file_log` receivers of the Collector | ClickHouse `otel.otel_logs`, kept 72 hours | Grafana dashboard **JayPay logs**, filtered by environment, services or dependencies, service, text or trace id |
| Traces | `tracing` with OpenTelemetry across HTTP and Kafka | ClickHouse `otel.otel_traces`, kept 72 hours | Grafana dashboard **JayPay traces**, with the waterfall of one trace and its logs |
| Metrics | `/metrics` on the management port 9080 | Prometheus, kept 3 days | Grafana dashboard **JayPay service overview**, the Grafana home page |

Each log record carries the trace id and span id of the request that wrote it, so a trace leads to its logs.

## Failure paths between services

Each row is a call that a flow moving money makes to another service, and each column one way the call fails, as in the [failure path table of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/architecture.md#failure-paths-between-services):

- Lost answer: no answer arrived, because the connection failed, the call ran past its timeout, or the answer was cut off before its end. The other service may have done the work. The caller cannot tell, so the flow asks again under the same id or asks the bank, and the sweeps and alerts of [flow-states.md](flow-states.md) follow it.
- 5xx: the other service answered 5xx and did nothing.
- Repeat after a change: a party changed after the first request, and the same request was sent again.

`HttpClient` in `backend/libs/common/src/http_client.rs` counts every call in `http_client_requests_seconds` by route, status and outcome, and Prometheus adds the caller as `service`, so a cell is the rate of the series it names. The dashboard JayPay flows shows these two columns by caller and route, and the repeats below by service, request and answer. `scripts/verify/check-docs.py` fails when a route that the adapters `banking.rs`, `money.rs` and `membership.rs` of these services call is missing here, or a row names a call they no longer make.

| Caller | Call | Lost answer | 5xx | Repeat after a change |
| --- | --- | --- | --- | --- |
| `money-service` | `/banking/account/{membershipId}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/account/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/account/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `money-service` | `/banking/firmbanking/recharge` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `money-service` | `/banking/firmbanking/recharge/rollback` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge/rollback", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/firmbanking/recharge/rollback", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `money-service` | `/banking/info` | `http_client_requests_seconds_count{service="money-service", uri="/banking/info", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/banking/info", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `money-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="money-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="money-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/banking/account/{membershipId}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/account/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/account/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/banking/firmbanking/close-as-not-paid` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/close-as-not-paid", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/close-as-not-paid", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/request` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/request", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/request", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/banking/firmbanking/void` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/banking/firmbanking/void", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `payment-service` | `/ledger/merchants` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/merchants", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/merchants", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/ledger/payouts` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="PAYOUT"}` |
| `payment-service` | `/ledger/payouts/confirm` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts/confirm", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/payouts/confirm", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="PAYOUT_CONFIRMATION"}` |
| `payment-service` | `/ledger/reconciliation` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/reconciliation", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/reconciliation", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/ledger/refunds` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/refunds", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/ledger/refunds", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="REFUND"}` |
| `payment-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="payment-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `payment-service` | `/money/decrease` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE"}`, together with the other caller of this route |
| `payment-service` | `/money/decrease/void` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE_VOID"}` |
| `remittance-service` | `/banking/firmbanking/close-as-not-paid` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/close-as-not-paid", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/close-as-not-paid", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/inquire` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/inquire", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/inquire", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/request` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/request", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/request", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/firmbanking/void` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/firmbanking/void", outcome="SERVER_ERROR"}` | not counted, banking-service answers from its earlier transfer without a counter |
| `remittance-service` | `/banking/info` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/info", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/banking/info", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `remittance-service` | `/ledger/bank-claims/answer` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/answer", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/bank-claims/answer", outcome="SERVER_ERROR"}` | not counted, money-service answers a claim that holds the same answer without a counter |
| `remittance-service` | `/ledger/transfers/confirm` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/transfers/confirm", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/ledger/transfers/confirm", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="TRANSFER_CONFIRMATION"}` |
| `remittance-service` | `/memberships/{membershipId}` | `http_client_requests_seconds_count{service="remittance-service", uri="/memberships/{membershipId}", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/memberships/{membershipId}", outcome="SERVER_ERROR"}` | a read, which changes nothing |
| `remittance-service` | `/money/decrease` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/decrease", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE"}`, together with the other caller of this route |
| `remittance-service` | `/money/increase` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="INCREASE"}` |
| `remittance-service` | `/money/increase/void` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/increase/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="INCREASE_VOID"}` |
| `remittance-service` | `/money/refund` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/refund", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="remittance-service", uri="/money/refund", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="REFUND"}` |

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

## The Rust version

This repository rewrote the backend in Rust, one service at a time, and every service of the stack now runs the image that this repository builds from `backend/services`. [infra/docker/service-images.yaml](../infra/docker/service-images.yaml) names the image of every service. The frontend, the Keycloak realms, the Compose stack, the Helm charts and the smoke and end-to-end tests come from the Java version, and the smoke and end-to-end tests are the bar that every Rust service has to pass. The stack runs neither Axon Server nor DynamoDB Local, see decision [0015](decisions/0015-the-stack-runs-every-service-from-the-rust-images.md). A Rust service with a database takes over the tables that the Java version left and leaves them so that the Java image still runs on them. The plan is in [chrysaor/JayPay#325](https://github.com/chrysaor/JayPay/issues/325).

The Java version at [v0.9.0](https://github.com/chrysaor/JayPay/tree/v0.9.0) has [architecture](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/architecture.md), [components](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/components.md), [news](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/news.md), [decisions](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/README.md), [retrospectives](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/retrospectives/README.md), [scorecard](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/scorecard.md), [test audit](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/test-audit.md) and the [documents from before its rebuild](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/legacy/README.md).
