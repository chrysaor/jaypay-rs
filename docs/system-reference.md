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

[docs/api-contract.md](api-contract.md) lists every endpoint with the fields and types of its query, request body and response body.

## Messaging and storage

Kafka carries a record for each step of a saga top-up, a remittance, a payment and its settlement, which the admin console shows as the event flow, and a record for each credited top-up, which money-query-service adds to the total of its address.

![money-service, payment-service and remittance-service write one record for each flow step to jaypay.flow.events, which event-flow-service reads. money-service writes one record for each credited top-up to jaypay.wallet.recharged, which money-query-service reads.](diagrams/kafka.svg)

money-service runs the top-up saga on the crate outlast in its own database and calls membership-service and banking-service over HTTP for its steps.

![Seven services each use their own PostgreSQL database, and membership-service reads the email encryption key from Vault.](diagrams/storage.svg)

`make diagrams` draws these four pictures from `deploy/envs/local/network-policy/calls.yaml`, `infra/docker/compose.yaml`, `infra/docker/service-images.yaml` and the Kafka producers and consumers that `scripts/verify/check-docs.py` finds in the code of the services, and `make verify` fails when a committed picture differs from what the script draws. [docs/services.md](services.md#money-service) walks through the saga top-up step by step.

## Services and components

Every service and site has a section in [services.md](services.md) with what it is responsible for, its data, calls, messaging, memory limit and configuration keys. The flow topic is `jaypay.flow.events`, and the topic of credited top-ups is `jaypay.wallet.recharged`.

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

Every service sends its traces to the OpenTelemetry Collector over OTLP HTTP, which writes them to ClickHouse. It writes its logs to stdout as JSON lines, and the Collector reads them from the container log files with its `file_log` receiver and writes them to ClickHouse too. Prometheus scrapes the metrics every 10 seconds. Grafana reads both stores. [services.md](observability.md#logs-traces-and-metrics-of-a-service) describes the logs, traces and metrics of a service.

| Signal | Source | Store | Where to look |
| --- | --- | --- | --- |
| Logs | The stdout of each service and of the dependency components, read by the `file_log` receivers of the Collector | ClickHouse `otel.otel_logs`, kept 72 hours | Grafana dashboard **JayPay logs**, filtered by environment, services or dependencies, service, text or trace id |
| Traces | `tracing` with OpenTelemetry across HTTP and Kafka | ClickHouse `otel.otel_traces`, kept 72 hours | Grafana dashboard **JayPay traces**, with the waterfall of one trace and its logs |
| Metrics | `/metrics` on the management port 9080 | Prometheus, kept 3 days | Grafana dashboard **JayPay service overview**, the Grafana home page |

Each log record carries the trace id and span id of the request that wrote it, so a trace leads to its logs.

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
| `payment-service` | `/money/decrease/void` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", status="IO_ERROR"}` | `http_client_requests_seconds_count{service="payment-service", uri="/money/decrease/void", outcome="SERVER_ERROR"}` | `jaypay_repeated_requests_total{service="money-service", request="DECREASE_VOID"}` |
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

## What every service shares

Each service that uses PostgreSQL gets its tables from the migrations in `migrations` of the service under `backend/services`, which the binary carries and sqlx applies when it starts, before it opens its ports, under a PostgreSQL advisory lock, so instances that start at once apply each migration once. Each records them in `_sqlx_migrations`. The first migration of each creates its schema with `if not exists`. It also creates tables that no service reads, and since 0.11.0 a later migration of each drops them: the Axon tables `association_value_entry`, `dead_letter_entry`, `domain_event_entry`, `saga_entry`, `snapshot_event_entry` and `token_entry`, their two sequences and `flyway_schema_history`, see decision [0023](decisions/archive/0001-0050/0023-0-11-0-drops-what-only-the-java-version-read.md). `make verify` fails when a migration of the last release changed, was removed, or a new one is numbered at or below it, and passes before the first release with nothing to compare. No migration puts a check on an enum column, so the database takes any status value and only the code checks it. Checks such as the `wallet` balance and the `payment` fee stay. See the rules in [CONTRIBUTING.md](../CONTRIBUTING.md#migrations).

Each of these services keeps a pool of up to ten connections and opens one when a caller needs it. `DATABASE_POOL_SIZE` sets the size for one service, and `DATABASE_POOL_WAIT_MS`, 3000 unless set, how long a caller waits for a connection. A request that gets none in that time while every connection of the pool is in use is answered with 503, `{"error": "DATABASE_BUSY"}` and `Retry-After: 1`, whatever the endpoint, because the store failure of that request becomes this answer in `backend/libs/common/src/server.rs`. A request that gets none while the pool is not full, because PostgreSQL does not answer, is answered with 503, `{"error": "DATABASE_UNAVAILABLE"}` and `Retry-After: 1`. A statement that fails on a connection it had stays a 500, because the service cannot tell whether it ran. A worker that gets none tries again on its next round. `db_pool_wait_seconds` is the wait of the callers that ask the pool for a connection or a transaction, and leaves out a statement that runs straight on the pool. `db_pool_timeouts_total` counts every caller that got none, for either reason, and the alerts `DatabasePoolFull` and `DatabaseConnectionNotGiven` read the pool, see [alerts.md](alerts.md). The readiness check runs its `SELECT 1` on the pool, so a pool that stays full for 2 seconds takes the pod out of traffic until a connection is free.

Each service works on at most 64 requests at once, `WORK_AT_ONCE`, and answers a request over that with 503, `{"error": "SERVICE_BUSY"}` and `Retry-After: 1` at once, before it reads the token or the body of the request, see decision [0125](decisions/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md). A request that waits is a request held in memory: before the limit, money-service held about 500 of them for the 3 seconds of the wait of its pool and was killed at its memory limit. Work that outlives its request, as the calls of banking-service to the bank do, keeps its place until it ends. `http_work_at_once` is the work of a service now, `http_work_at_once_max` the limit and `http_work_refused_total` the requests it refused, which are not in `http_server_requests_seconds`. The management port is not behind the limit. Nothing is kept back for the workers: they wait for a connection in the same line as the requests. `db_pool_connections_pending` counts the callers that asked the pool through the service and not a worker that took a connection straight from it.

| Who holds connections | At rest | While a rollout runs the old and the new pod |
| --- | --- | --- |
| Seven services, 10 each | 70 | 140 |
| Keycloak, `KC_DB_POOL_MAX_SIZE` | 10 | 10 |
| Total | 80 | 150 |

PostgreSQL runs with `max_connections=200` in Compose and in `local`, `dev` and `prod`, and keeps 3 of them for a superuser. `make verify` adds up the pools of an environment, each service with its replicas and the pod a rollout adds, and fails when they do not fit, `scripts/verify/database_connections.py`. An idle connection costs PostgreSQL about 1.8 MiB, so 150 open connections take about 270 MiB of the 512 MiB limit. `make smoke` fails when PostgreSQL uses more than 80% of its memory limit. PostgreSQL runs with `jit=off` everywhere, because a backend that compiled one query keeps about 20 MiB and a pool keeps that backend, see decision [0120](decisions/0120-postgresql-runs-without-jit.md). `make verify` fails when Compose or a chart starts it without that setting. See decisions [0098](decisions/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md) and, for the memory limit, [0034](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0034-postgres-memory-limit-of-512-mib.md).

Every connection of a pool waits for a lock for at most `DATABASE_LOCK_WAIT_MS`, 1000 unless set, and PostgreSQL ends a session that stays idle inside a transaction for `DATABASE_IDLE_TRANSACTION_MS`, 10000 unless set, which gives its rows back. A statement that got no lock in time ends with SQLSTATE `55P03` and a transaction PostgreSQL ended to break a deadlock with `40P01`. The store counts each in `db_lock_timeouts_total` and `db_deadlocks_total`, the transaction changes nothing, and a request among them is answered with 503 `RECORD_BUSY` and `Retry-After: 1`. A statement runs for at most `DATABASE_STATEMENT_MS`, 10000 unless set, and PostgreSQL ends a longer one with `57014`, which the store counts in `db_statement_timeouts_total`. Every 15 seconds a service measures the oldest open transaction of its database, `db_oldest_transaction_seconds`, and the dead rows of its queue tables, `db_queue_dead_rows`, decision [0123](decisions/0123-a-statement-runs-for-ten-seconds-at-most.md). The migrations at the start wait for a lock and run without these limits, decision [0100](decisions/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md).

No transaction is open while a service calls another service or the bank, and a transaction that takes more than one lock takes them in this order, so two transactions cannot wait for each other:

| Service | Order |
| --- | --- |
| membership-service | One row of `membership`. |
| banking-service | A registration takes the advisory lock of the member, then the rows of that member. The reconciliation of a day takes the advisory lock of the day, then its run, then its differences. An action on a difference locks that difference only. |
| money-service | The row of `wallet_change` of the request, then the advisory lock of the receivables of the merchant when a payout sets a receivable off, then the one wallet the request changes. No transaction changes two wallets. An answer to a bank claim locks that claim only, and an action on a difference of the bank balance that difference only. |
| remittance-service | One row of `remittance` in each transaction. The sweep takes its row with `SKIP LOCKED` and does not wait. |
| payment-service | The row of `payment`, then the advisory lock of the merchant, for its payouts or for its refund limit, then the row of `merchant`, then the row of `refund`. An action on a payout locks that payout only. The sweeps take their rows with `SKIP LOCKED`. |
| every service with approvals | One row of `approval_request`. |

Every service reads a request body into a struct of its own through `backend/libs/common/src/body.rs`, each field in its JSON type only: text as a string, an amount as an integer, a flag as `true` or `false`. A body that does not fit answers 400 and a content type that is not JSON 415, and a field the struct does not name is ignored, decision [0099](decisions/0099-a-request-body-is-read-into-a-struct-in-its-own-json-types.md).

money-service, remittance-service and payment-service hand each flow step to a queue of 1024 steps and never wait for Kafka on the request thread, in a saga step or in a settlement run. One task sends the steps in order and connects to the broker on the first one, so the service starts and answers while Kafka does not answer. A send that gets no answer within 2 seconds is dropped with a `WARN` line, and the next step connects again. A step that finds the queue full is dropped with a `WARN` line too, so a flow can miss steps in the admin console while Kafka is down, and the top-up, the remittance or the payment itself is not held back.

## Database connections

Every service that has a database reads its address from `DATABASE_URL` and its password from `DATABASE_PASSWORD`. The query of the URL says whether the connection is encrypted:

| `DATABASE_URL` | Connection |
| --- | --- |
| no `sslmode` | TLS when the server offers it, without a check of its certificate, and no TLS otherwise. The Compose stack and the local cluster run a PostgreSQL without TLS, so their connections stay as they were |
| `?sslmode=verify-full&sslrootcert=<file>` | TLS only, and the certificate of the server must come from an authority in `<file>` and name the host of the URL. An environment whose database is outside the cluster uses this, decision [0037](decisions/archive/0001-0050/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md) |
| `?sslmode=disable` | never TLS |

A service whose database presents a certificate that does not pass the check ends its start at once and does not wait as it does for a database that is not up yet.

## Service identity

On Kubernetes a service proves its name to the service it calls with a token of its Kubernetes service account, decision [0076](decisions/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md). `SERVICE_IDENTITY` chooses the way: `deploy/envs/*/service.yaml` sets `proven` and `infra/docker/compose.yaml` sets `declared`, and a service does not start without one of the two.

- The service chart mounts at `/var/run/jaypay/service-tokens/<service>` a token for each service named by a `SERVICE_*_URL` of the workload, with that service as the audience and a life of 10 minutes, which the kubelet renews. The HTTP client of `jaypay_common` reads the file of the host it calls before every request and sends it in `X-JayPay-Service-Token`. The gateway mounts a token for each service it routes to, and a Lua `EnvoyExtensionPolicy` removes the header a client sends and puts the token of the service in the path `/api/<service>/`.
- On `proven` the receiver checks the signature with the keys the API server publishes, which it reads with its own token from `/var/run/jaypay/identity`, keeps for 5 minutes and reads again, at most every 10 seconds, for a key it does not know. It checks the issuer, that the audience is itself and that the token has not expired. The caller is the service account of the token, a service of the same namespace or the proxies of the gateway, whose account starts with `gatewayAccount` of the service chart.
- Refusals: 401 `SERVICE_TOKEN_MISSING` without a token, 401 `SERVICE_TOKEN_INVALID` for a wrong signature, issuer or audience or an expired token, 503 `SERVICE_KEYS_NOT_READ` when the keys cannot be read, 403 `SERVICE_NAME_MISMATCH` when `X-JayPay-Service` names another service than the token, 403 `CALLER_NOT_ALLOWED` for another account or a route the caller may not call, 403 `STAFF_HEADER_NOT_FROM_GATEWAY` for `X-JayPay-Staff`, `X-JayPay-Staff-Roles` or `X-JayPay-Staff-Groups` from a caller other than the gateway, and 403 `SITE_HEADER_NOT_FROM_GATEWAY` for `X-JayPay-Customer-Site` or `X-JayPay-Member-Id` from one. Each counts in `service_identity_refusals_total` with its reason as `reason`.
- `backend/libs/common/callers.json` lists for each service the routes other services call and which services may call each. The gateway may call every route. The `charts` step of `make verify` fails when the callers it lists for a service differ from the services the NetworkPolicy lets reach its `http` port.
- A request that passes carries the proven name in `X-JayPay-Service` and `X-JayPay-Service-Proof: PROVEN`, which both modes remove from what a caller sends. A change record keeps it in `service_proof`, see [docs/change-records.md](change-records.md).
- `make k8s-smoke` sends its direct calls to banking-service and money-service with a token of the gateway's account that `kubectl create token` makes, and checks that banking-service refuses a token of payment-service that names remittance-service, a call without a token, a token of money-query-service on a route it may not call, and a token of payment-service that names a staff member.

## Images, memory and start of a service

Every service of the stack runs the image that this repository builds from `backend/services`, and [infra/docker/service-images.yaml](../infra/docker/service-images.yaml) names the image of each. The smoke and end-to-end tests are the bar that every service has to pass. The stack runs neither Axon Server nor DynamoDB Local, see decision [0015](decisions/archive/0001-0050/0015-the-stack-runs-every-service-from-the-rust-images.md).

The image of a service is one statically linked binary with its libraries on a distroless static base, with the busybox of the health check. It holds no runtime. Of the 13.9 MB of banking-service at 0.10.0, the binary is 6.8 MB and the base 7 MB.

The values below are those of the release 0.10.0, measured on 2026-12-02 on an arm64 Docker VM with 6 CPUs and 21.45 GiB of memory, each in one run. No later release was measured this way, and [load.md](load.md) has what a service uses under load. The size of an image is the sum of its layers as `docker history` reports them. The memory is what `docker stats` reports for the container of the Compose stack 60 seconds after `make up` from empty volumes and right after `make smoke`, and on the local cluster what `crictl stats` reports, as the range over the three environments of `make k8s-up`. The start is the time from the start of the container to the log line `started` of the service.

| Service | Image | Memory, idle | Memory, after the smoke | On the cluster, idle | On the cluster, after the smoke |
| --- | --- | --- | --- | --- | --- |
| banking-service | 13.9 MB | 2.1 MiB | 2.6 MiB | 1.8 to 1.9 MB | 2.4 to 2.7 MB |
| membership-service | 14.5 MB | 1.9 MiB | 2.9 MiB | 1.9 to 2.5 MB | 2.9 to 3.5 MB |
| money-service | 16.6 MB | 2.5 MiB | 3.3 MiB | 2.2 to 9.1 MB | 3.4 to 10.1 MB |
| payment-service | 15.5 MB | 2.4 MiB | 3.1 MiB | 2.0 to 2.9 MB | 2.8 to 3.8 MB |
| remittance-service | 15.5 MB | 1.9 MiB | 2.5 MiB | 1.9 to 7.1 MB | 2.6 to 8.4 MB |
| money-query-service | 14.7 MB | 2.0 MiB | 2.2 MiB | 1.9 to 2.4 MB | 2.2 to 2.7 MB |
| money-aggregation-service | 12.6 MB | 1.7 MiB | 1.8 MiB | 1.7 to 5.7 MB | 1.7 to 5.8 MB |
| event-flow-service | 14.8 MB | 2.3 MiB | 2.5 MiB | 1.9 to 2.0 MB | 2.4 to 2.6 MB |
| The eight services | 118 MB, and 68 MB with each shared layer counted once | 17 MiB | 21 MiB | | |

- A service started in 0.09 to 0.17 seconds. `make up` from empty volumes took 32 seconds until every container was healthy, because it also waits for Keycloak, Kafka and the other dependencies, and `make k8s-up` took 263 seconds for three environments.
- The whole Compose stack of 21 containers used 1966 MiB idle and 2041 MiB after the smoke test. That memory belongs to what the services depend on: after the smoke test Keycloak used 547 MiB, Kafka 374 MiB, Grafana 291 MiB, kafka-ui 269 MiB, ClickHouse 161 MiB, the gateway 109 MiB and PostgreSQL 106 MiB.
- At that release a service requested 64 MiB on the cluster and was limited to 64 MiB, so the eight services reserved 512 MiB of an environment.
- A second run moves the memory of a service by under 1 MiB. Request latency and throughput were not part of this measurement.
