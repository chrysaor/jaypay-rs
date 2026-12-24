# System reference

How the workloads of JayPay fit together: the request path, the calls between services, messaging, storage, the components the stack runs and what every service shares. [services.md](services.md) describes each service and site on its own, [observability.md](observability.md) how a service is observed and which series a failed call writes, and [SECURITY.md](../SECURITY.md#service-identity) how a service proves its name.

- Nine services. Each serves HTTP endpoints and uses its own PostgreSQL database, each but wallet-service has a host port, and payment-service also settles the paid payments every 30 seconds.
- Four nginx containers serve the customer site, the admin console, the partner test site and the settlement site.
- One gateway, Envoy Gateway, is the entry of the sites and forwards `/api/<service>/...` to the services.
- Keycloak signs staff in for the admin console and the settlement site and customers in for the customer site and the partner test site.

## Overview

![A browser opens one of the 6 sites of the gateway: the customer site on port 8090, the admin console on port 8091, the partner test site on port 8094, the settlement site on port 8097, the demo shop on port 8098, the developer site on port 8099. The gateway serves the pages, sends the sign-in to Keycloak, which holds the realms customer, staff, partner, checks the token and forwards the API calls to the 9 services: banking-service, membership-service, money-service, payment-service, remittance-service, wallet-service, event-flow-service, money-aggregation-service, money-query-service. 8 of them use a PostgreSQL database of their own, 4 write to Kafka and 3 read from it, and membership-service reads the email encryption key from Vault. A ClickHouse of its own copies payments, payouts and the ledger from PostgreSQL, and payment-service reads the reports of the settlement site from it. Every service sends logs and traces to the OpenTelemetry Collector, which stores them in ClickHouse, Prometheus scrapes the metrics and sends its alerts to Alertmanager, which delivers them to Slack and Discord, and Grafana shows all three.](diagrams/overview.svg)

## Request path

The browser calls only its own site, and each site is a port of the gateway: 8090 for the customer site, 8091 for the admin console, 8094 for the partner test site, 8097 for the settlement site, 8098 for the demo shop and 8099 for the developer site. The demo shop and the developer site have no sign-in, and the gateway forwards none of their requests to a JayPay service: `/api/` of the demo shop goes to shop-server, the server of the shop, which opens and reads checkout sessions on port 8090 with its API key, as the server of a company outside JayPay does.

- The gateway strips `/api/<service>` and forwards the rest of the path to that service, for the methods and paths in the route table of the site. A path without a route gets the 404 of the site.
- For the customer site it checks the customer's Keycloak token on every route but the sign-up, answers 401 without a valid one, and tells the service which member signed in. It also passes the sign-in pages of the Keycloak realm `customer`.
- For the admin console it first checks the Keycloak token: it answers 401 without a valid token and 403 when the role is not enough. It also passes the sign-in pages of the Keycloak realm `staff`, so the browser and the tokens see one origin.
- For the partner test site it passes the sign-in pages of the Keycloak realm `partner` and forwards no API route.
- For the settlement site it checks the staff token of the client `jaypay-settlement-site` and forwards a route to payment-service only when the role of the token and one of its groups open the view of the route. It answers 401 without a valid token and 403 otherwise, and passes the sign-in pages of the Keycloak realm `staff`.
- In the cluster it limits how many requests one address may send to the customer API.
- payment-service starts the requests of the settlement on its own.

![The gateway serves the customer site from frontend-web on port 8090, passes the sign-in of the realm customer to Keycloak, checks the customer token against the realm keys on every route but the sign-up, and forwards the API routes of its screens to banking-service, membership-service, money-service, payment-service, remittance-service, wallet-service. On port 8091 it serves the admin console from frontend-admin, passes the sign-in of the realm staff to Keycloak, checks the staff token and the role of every call against the realm keys, and then forwards to banking-service, event-flow-service, membership-service, money-aggregation-service, money-query-service, money-service, payment-service, remittance-service, wallet-service. On port 8094 it serves the partner test site from frontend-partner and passes the sign-in of the realm partner to Keycloak. On port 8097 it serves the settlement site from frontend-settlement, passes the sign-in of the realm staff to Keycloak, checks the staff token, its role and its groups for the view of every call, and then forwards to payment-service. On port 8098 it serves the demo shop from frontend-shop and forwards /api/ to shop-server, which stands for the server of a company outside JayPay: it opens and reads checkout sessions on port 8090 with its API key. On port 8099 it serves the developer site from frontend-developers. Neither of the two has a sign-in.](diagrams/request-path.svg)

The services then call each other over HTTP. Each row is a caller, each column the service it calls, and each cell what the caller asks for.

![The calls between services: six callers and the three services they call, with the purpose of every call.](diagrams/service-calls.svg)

[docs/api-contract.md](api-contract.md) lists every endpoint with the fields and types of its query, request body and response body.

## Messaging and storage

Kafka carries a record for each step of a saga top-up, a remittance, a payment and its settlement, which the admin console shows as the event flow, a record for each credited top-up, which money-query-service adds to the total of its address, and a record for each entry the ledger posted, which wallet-service reads to learn the steps of its top-ups.

![money-service, payment-service, remittance-service, wallet-service write one record for each flow step to jaypay.flow.events, which event-flow-service reads. money-service writes one record for each posted entry to jaypay.ledger.entries, which wallet-service reads. money-service writes one record for each credited top-up to jaypay.wallet.recharged, which money-query-service reads.](diagrams/kafka.svg)

money-service runs the top-up saga on the crate outlast in its own database and calls membership-service and banking-service over HTTP for its steps.

![Seven services each use their own PostgreSQL database, and membership-service reads the email encryption key from Vault.](diagrams/storage.svg)

`make diagrams` draws these four pictures from `deploy/envs/local/network-policy/calls.yaml`, `infra/docker/compose.yaml`, `infra/docker/service-images.yaml` and the Kafka producers and consumers that `scripts/verify/check-docs.py` finds in the code of the services, and `make verify` fails when a committed picture differs from what the script draws. [docs/services.md](services.md#money-service) walks through the saga top-up step by step.

## Components

Every service and site has a section in [services.md](services.md) with what it is responsible for, its data, calls, messaging, memory limit and configuration keys. This table lists them with their host ports.

| Service | Role | Host port |
| --- | --- | --- |
| [membership-service](services.md#membership-service) | Members and their customer accounts in Keycloak | none |
| [banking-service](services.md#banking-service) | Bank accounts and firm banking against a fake bank | none |
| [money-service](services.md#money-service) | Wallet balances, top-ups through a saga and the double-entry ledger | none |
| [remittance-service](services.md#remittance-service) | Sends money to a member or a bank account | none |
| [payment-service](services.md#payment-service) | Payments to merchants and their settlement every 30 seconds | none |
| [money-aggregation-service](services.md#money-aggregation-service) | Sums the wallet balances of one address | none |
| [money-query-service](services.md#money-query-service) | Read model of top-ups per address | none |
| [event-flow-service](services.md#event-flow-service) | Collects the steps of each money flow for the admin console | none |
| [wallet-service](services.md#wallet-service) | Runs the top-ups started on its route, which no customer reaches until the handover | none |
| [traffic-generator](services.md#traffic-generator) | Keeps a few members topping up, sending and paying, so a quiet stack has data | none |
| [frontend-web](services.md#frontend-web) | Customer site | none |
| [frontend-admin](services.md#frontend-admin) | Admin console | none |
| [frontend-partner](services.md#frontend-partner) | Partner test site, signs in with a JayPay account over OIDC or SAML | none |
| [frontend-settlement](services.md#frontend-settlement) | Settlement site, payouts, reconciliation and the payout stop by role and group | none |
| [frontend-shop](services.md#frontend-shop) | Demo shop, the site of a company outside JayPay that takes JayPay payments | none |
| [shop-server](services.md#shop-server) | The server of the demo shop: holds its API key, opens a checkout session for each order and reads the result | none |
| [frontend-developers](services.md#frontend-developers) | Developer site, the documentation a merchant takes payments with | none |
| [gateway](services.md#gateway) | Envoy Gateway: routes, token checks and rate limits | 8090, 8091, 8094, 8097, 8098, 8099 |

Inside Compose every service listens on port 8080 and is reached by its service name, for example `http://membership-service:8080`. Every service serves health and metrics on the management port 9080, which no host port publishes.

The stack also runs components that this repository does not build. Keycloak holds the credentials and issues the tokens of customers, staff and partners. membership-service owns the member data and creates the customer account in Keycloak at sign-up, so it never signs anyone in.

| Component | Role | Used by |
| --- | --- | --- |
| Keycloak | Sign-in, credentials and tokens for the realms `customer`, `staff` and `partner` | The gateway checks its tokens, the four sites with a sign-in send the browser to it, membership-service creates customer accounts in it |
| keycloak-config | Applies the realm configuration at start and exits | Keycloak |
| PostgreSQL | One database for each service that stores data, and one for Keycloak | Every service but money-aggregation-service, and Keycloak |
| Kafka | The flow topic, `jaypay.wallet.recharged` and `jaypay.ledger.entries` | money-service, remittance-service, payment-service and wallet-service write, money-query-service, event-flow-service and wallet-service read |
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

## What every service shares

Each service that uses PostgreSQL gets its tables from the migrations in `migrations` of the service under `backend/services`, which the binary carries and sqlx applies when it starts, before it opens its ports, under a PostgreSQL advisory lock, so instances that start at once apply each migration once. money-service is the exception, below. Each records them in `_sqlx_migrations`. A migration that starts with `-- no-transaction` runs outside a transaction, which `CREATE INDEX CONCURRENTLY` needs. Before `money-service migrate` applies its migrations it drops `ledger_entry_posting_xid` when a build that did not end left it not valid or on other columns and its migration `0057` is not recorded, see decision [0181](decisions/archive/0.21.0/0181-every-ledger-row-carries-the-id-of-the-transaction-that-posted-it.md). money-service does not migrate when it starts. Two commands of its binary run once before it, in Compose as the services `money-bootstrap` and `money-migrate` and in a cluster as two Jobs in sync waves before its Deployment, see decisions [0194](decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md) and [0196](decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md): `money-service bootstrap`, signed in as the administrator, applies its migrations up to `0020`, the last one that needs the administrator, when they are not applied, and gives the database `money` and every object of its schema `public` to `money_owner`, refusing an object of an extension or of a role other than itself, and `money-service migrate`, signed in as `money_migrator`, becomes `money_owner`, refuses a database whose `0020` is not applied or that does not yet belong to `money_owner` with every object of its schema `public`, as after a bootstrap that stopped half way, and applies the rest. Each reads only `DATABASE_URL` and `DATABASE_PASSWORD`, and ends with a code that is not 0 when it fails. money-service itself signs in as `money_service` and, on its pool and on the pool of the reconciliation, refuses to start when the role holds more than the service may, a superuser, an owner of anything, a member of any role, a right to create in the schema or the database or to rewrite the journal, or when a migration it was built with is missing, failed or has another checksum, or an unknown one is older than its newest. An unknown migration newer than every one it knows is the release after, and it starts. The first migration of each creates its schema with `if not exists`. It also creates tables that no service reads, and since 0.11.0 a later migration of each drops them: the Axon tables `association_value_entry`, `dead_letter_entry`, `domain_event_entry`, `saga_entry`, `snapshot_event_entry` and `token_entry`, their two sequences and `flyway_schema_history`, see decision [0023](decisions/archive/0.11.0/0023-0-11-0-drops-what-only-the-java-version-read.md). `make verify` fails when a migration of the last release changed, was removed, or a new one is numbered at or below it, and passes before the first release with nothing to compare. No migration puts a check on an enum column, so the database takes any status value and only the code checks it. Checks such as the `wallet` balance and the `payment` fee stay. See the rules in [CONTRIBUTING.md](../CONTRIBUTING.md#migrations).

Each of these services keeps a pool of up to ten connections and opens one when a caller needs it. `DATABASE_POOL_SIZE` sets the size for one service, at least 2 so that a worker whose statement runs for long leaves a connection to the requests, while the repair of the checkpoint of the bank balance runs on a connection of its own outside the pool, its lock, its waits for the comparison, its reads and its writes, money-service keeps a second pool of `DATABASE_RECONCILIATION_POOL_SIZE` connections, 3 unless set, for the reconciliation of the ledger alone, under the `application_name` `money-service-reconciliation`, which waits at most a second for a connection, and `DATABASE_POOL_WAIT_MS`, 3000 unless set, how long a caller waits for a connection. A request that gets none in that time while every connection of the pool is in use is answered with 503, `{"error": "DATABASE_BUSY"}` and `Retry-After: 1`, whatever the endpoint, because the store failure of that request becomes this answer in `backend/libs/common/src/server.rs`. A request that gets none while the pool is not full, because PostgreSQL does not answer, is answered with 503, `{"error": "DATABASE_UNAVAILABLE"}` and `Retry-After: 1`. A statement that fails on a connection it had stays a 500, because the service cannot tell whether it ran. A worker that gets none tries again on its next round. `db_pool_wait_seconds` is the wait of the callers that ask the pool for a connection or a transaction, and leaves out a statement that runs straight on the pool. `db_pool_timeouts_total` counts every caller that got none, for either reason, and the alerts `DatabasePoolFull` and `DatabaseConnectionNotGiven` read the pool, see [alerts.md](alerts.md). The readiness check runs its `SELECT 1` on the pool, so a pool that stays full for 2 seconds takes the pod out of traffic until a connection is free.

Each service works on at most 64 requests at once, `WORK_AT_ONCE`, and answers a request over that with 503, `{"error": "SERVICE_BUSY"}` and `Retry-After: 1` at once, before it reads the token or the body of the request, see decision [0125](decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md). A request that waits is a request held in memory: before the limit, money-service held about 500 of them for the 3 seconds of the wait of its pool and was killed at its memory limit. Work that outlives its request, as the calls of banking-service to the bank do, keeps its place until it ends. `http_work_at_once` is the work of a service now, `http_work_at_once_max` the limit and `http_work_refused_total` the requests it refused, which are not in `http_server_requests_seconds`. The management port is not behind the limit. Nothing is kept back for the workers: they wait for a connection in the same line as the requests. `db_pool_connections_pending` counts the callers that asked the pool through the service and not a worker that took a connection straight from it.

| Who holds connections | At rest | While a rollout runs the old and the new pod |
| --- | --- | --- |
| Seven services, 10 each | 70 | 140 |
| Keycloak, `KC_DB_POOL_MAX_SIZE` | 10 | 10 |
| The bootstrap and the migration of money-service, one each while it runs | 2 | 2 |
| Total | 82 | 152 |

PostgreSQL runs with `max_connections=200` in Compose and in `local`, `dev` and `prod`, and keeps 3 of them for a superuser. `make verify` adds up the pools of an environment, each service with its replicas and the pod a rollout adds, and fails when they do not fit, `scripts/verify/database_connections.py`. An idle connection costs PostgreSQL about 1.8 MiB, so 150 open connections take about 270 MiB of the 512 MiB limit. `make smoke` fails when PostgreSQL uses more than 80% of its memory limit. PostgreSQL runs with `jit=off` everywhere, because a backend that compiled one query keeps about 20 MiB and a pool keeps that backend, see decision [0120](decisions/archive/0.17.0/0120-postgresql-runs-without-jit.md). `make verify` fails when Compose or a chart starts it without that setting. See decisions [0098](decisions/archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md) and, for the memory limit, [0034](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0034-postgres-memory-limit-of-512-mib.md).

Every connection of a pool waits for a lock for at most `DATABASE_LOCK_WAIT_MS`, 1000 unless set, and PostgreSQL ends a session that stays idle inside a transaction for `DATABASE_IDLE_TRANSACTION_MS`, 10000 unless set, which gives its rows back. A statement that got no lock in time ends with SQLSTATE `55P03` and a transaction PostgreSQL ended to break a deadlock with `40P01`. The store counts each in `db_lock_timeouts_total` and `db_deadlocks_total`, the transaction changes nothing, and a request among them is answered with 503 `RECORD_BUSY` and `Retry-After: 1`. A statement runs for at most `DATABASE_STATEMENT_MS`, 10000 unless set, and PostgreSQL ends a longer one with `57014`, which the store counts in `db_statement_timeouts_total`. A transaction runs for at most `DATABASE_TRANSACTION_MS`, 300000 unless set, and PostgreSQL ends a longer one with `25P04` and closes its connection, which the store counts in `db_transaction_timeouts_total`. A service does not start when it is not longer than the limits of a statement and of an idle transaction, decision [0191](decisions/archive/0.21.0/0191-a-transaction-runs-for-five-minutes-at-most.md). Every 15 seconds a service measures the oldest open transaction of its database, `db_oldest_transaction_seconds`, and the dead rows of its queue tables, `db_queue_dead_rows`, decision [0123](decisions/archive/0.17.0/0123-a-statement-runs-for-ten-seconds-at-most.md). The migrations wait for a lock and run without these limits, decision [0100](decisions/archive/0.15.0/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md).

No transaction is open while a service calls another service or the bank, and a transaction that takes more than one lock takes them in this order, so two transactions cannot wait for each other:

| Service | Order |
| --- | --- |
| membership-service | One row of `membership`. |
| banking-service | A registration takes the advisory lock of the member, then the rows of that member. The reconciliation of a day takes the advisory lock of the day, then its run, then its differences. An action on a difference locks that difference only. |
| banking-service payout attempt in tests | Take the same transaction advisory lock as account registration before checking the destination and claiming the attempt. Hold it through commit. |
| money-service | The prefix of the path, then the wallet, then the balance rows of `account_balance` in the order of their account type and owner, each compared as text. The prefix is the row of `wallet_change` of the request, or the row of `ledger_hold` of a hold, or for an adjustment the lock of its `requestId`, then the lock of the staff member and the day, then the payout control. A payout reads the payout control before it locks its debit, and then takes the advisory lock of the receivables of the merchant when it sets a receivable off. A refund reads `refund_line_authority` before it locks its debit. Before a refund or an adjustment checks the holds, it takes every balance row its entry writes, in that order, and creates a missing one before it takes the next, and a refund of a payment first locks the wallet of its payer. The order is the one of the first lock of each row, and `tests/lock_order.rs` checks it. No transaction changes two wallets. An answer to a bank claim locks that claim only, and an action on a difference of the bank balance that difference only. |
| money-service cash allocation | In the pass, the row of `cash_pass` with its lease. Then the transaction advisory lock for account, currency and statement day, then the request, bank transactions in transaction number order, then the distinct advisory locks for ledger line IDs modulo 64 in ascending order, then expected movements in movement ID order. The database enforces unique use of each transaction, posting and movement. |
| money-service pins of the statements of the bank | The row of `cash_pass` with its lease, then the transaction advisory lock for account, currency and statement day of each day it pins, the lock of the cash allocation, in the order of the days, then the rows of `cash_statement_pin`. The days of one step need not follow one another. It takes no other lock. The start of the matching takes the row of `cash_pass`, then the row of `cash_genesis`. The lease is taken and renewed in statements of their own, which wait for the same row. |
| money-service matching of the lines of the bank with the ledger | Every transaction first locks the row of `cash_pass` with its lease, so two instances never write at once. A page of entries: then the new rows of `cash_item`. The lines of a day: the advisory lock of the day as above, then the rows of `cash_item` by `item_id`. A match: the advisory lock of the day, `cash_allocation`, `cash_allocation_bank`, the advisory locks `cash-posting` by number, `expected_cash_movement`, then the rows of `cash_item`. A pair of two items the bank has no other side of: for two lines of the bank the advisory locks of their days in the order of the days, then the row of `wallet_change` of the top-up, then, as for every pair, the two rows of `cash_item` by `item_id` and the new row of `cash_internal_pair`. A pair of two entries locks no row of `wallet_change`. A step of a top-up, which holds that row, takes no row of `cash_pass`, no lock of a day and no row of `cash_item`, so the pass only ever waits for it, at most the time of a step, and the other way round never. It locks no row of the journal. |
| money-service results of the days of the bank | One transaction that first locks the row of `cash_pass` with its lease, reads the pins, the accepted ledgers, the items, the matches and the pairs without a lock, and adds rows to `cash_bridge_result`. It takes no other lock. `GET /ledger/cash-reconciliation/days` and `/items` read in a read-only snapshot and lock nothing. |
| money-service payout reservation in tests | Take the transaction advisory lock for the currency before reading reservations and limits. Hold the shared payout control lock from the gate check through commit. Test fixtures set limits before contention. Future provisioning must take the same currency lock before changing the limits for that currency. |
| remittance-service | One row of `remittance` in each transaction. The sweep takes its row with `SKIP LOCKED` and does not wait. |
| payment-service | The row of `payment`, then the advisory lock of the merchant, for its payouts or for its refund limit, then the row of `merchant`, then the row of `refund`. An action on a payout locks that payout only. The sweeps take their rows with `SKIP LOCKED`. |
| every service with approvals | One row of `approval_request`. |

Every service reads a request body into a struct of its own through `backend/libs/common/src/body.rs`, each field in its JSON type only: text as a string, an amount as an integer, a flag as `true` or `false`. A body that does not fit answers 400 and a content type that is not JSON 415, and a field the struct does not name is ignored, decision [0099](decisions/archive/0.15.0/0099-a-request-body-is-read-into-a-struct-in-its-own-json-types.md).

money-service, remittance-service and payment-service hand each flow step to a queue of 1024 steps and never wait for Kafka on the request thread, in a saga step or in a settlement run. One task sends the steps in order and connects to the broker on the first one, so the service starts and answers while Kafka does not answer. A send that gets no answer within 2 seconds is dropped with a `WARN` line, and the next step connects again. A step that finds the queue full is dropped with a `WARN` line too, so a flow can miss steps in the admin console while Kafka is down, and the top-up, the remittance or the payment itself is not held back.

## Database connections

Every service that has a database reads its address from `DATABASE_URL` and its password from `DATABASE_PASSWORD`. The query of the URL says whether the connection is encrypted:

| `DATABASE_URL` | Connection |
| --- | --- |
| no `sslmode` | TLS when the server offers it, without a check of its certificate, and no TLS otherwise. The Compose stack and the local cluster run a PostgreSQL without TLS, so their connections stay as they were |
| `?sslmode=verify-full&sslrootcert=<file>` | TLS only, and the certificate of the server must come from an authority in `<file>` and name the host of the URL. An environment whose database is outside the cluster uses this, decision [0037](decisions/archive/0.13.0/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md) |
| `?sslmode=disable` | never TLS |

A service whose database presents a certificate that does not pass the check ends its start at once and does not wait as it does for a database that is not up yet.
