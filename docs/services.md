# Services

This page describes each of the eight services, the three nginx sites in `frontend/apps` and the gateway. Every service runs the Rust image that this repository builds from `backend/services`, as `infra/docker/service-images.yaml` names it. The values in each table come from `infra/docker/compose.yaml`, `deploy/envs/local/network-policy/calls.yaml` and the code of the services. `make verify` compares the host port, the memory limit and the HTTP calls of every table with those files. Every service also listens on the management port 9080 for health, the liveness and readiness probes and the Prometheus metrics, set once in `backend/libs/common/src/server.rs`. No host port publishes it, and in the cluster only Prometheus reaches it. The host port serves no OpenAPI pages.

Each service that uses PostgreSQL gets its tables from the migrations in `migrations` of the service under `backend/services`, which the binary carries and sqlx applies when it starts, before it opens its ports, under a PostgreSQL advisory lock, so instances that start at once apply each migration once. Each records them in `_sqlx_migrations`. The first migration of each is the schema of the Java version 0.9.0 with `if not exists`, so it takes over a database the Java version made. Since 0.11.0 a later migration of each drops what only the Java version read, the Axon tables `association_value_entry`, `dead_letter_entry`, `domain_event_entry`, `saga_entry`, `snapshot_event_entry` and `token_entry`, their two sequences and `flyway_schema_history`, so the Java version 0.9.0 no longer starts on such a database, see decision [0023](decisions/0023-0-11-0-drops-what-only-the-java-version-read.md). `make verify` fails when a migration of the last release changed, was removed, or a new one is numbered at or below it, and passes before the first release with nothing to compare. No migration puts a check on an enum column, so the database takes any status value and only the code checks it. Checks such as the `wallet` balance and the `payment` fee stay. See the rules in [CONTRIBUTING.md](../CONTRIBUTING.md#migrations).

Each of these services keeps a fixed pool of three connections, set once as `POOL_SIZE` in `backend/libs/common/src/database.rs`, and Keycloak keeps up to ten. An idle connection costs PostgreSQL about 1.8 MiB, so the seven services that use PostgreSQL and Keycloak hold about 31 connections at most. With the Hikari default of ten each, the nine Java services of that time held 93 and filled the 256 MiB limit the postgres container had then. The limit is 512 MiB, so the shared buffers can fill with data and leave more than half of it free. `make smoke` fails when PostgreSQL uses more than 80% of its memory limit. See decisions [0033](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0033-three-postgres-connections-per-service.md) and [0034](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0034-postgres-memory-limit-of-512-mib.md).

money-service, remittance-service and payment-service hand each flow step to a queue of 1024 steps and never wait for Kafka on the request thread, in a saga step or in a settlement run. One task sends the steps in order and connects to the broker on the first one, so the service starts and answers while Kafka does not answer. A send that gets no answer within 2 seconds is dropped with a `WARN` line, and the next step connects again. A step that finds the queue full is dropped with a `WARN` line too, so a flow can miss steps in the admin console while Kafka is down, and the top-up, the remittance or the payment itself is not held back.

## Log levels

Every service logs at `INFO` in local, dev and prod alike, decision [0033](decisions/0033-every-environment-logs-at-info.md), and its levels follow the rule in [CONTRIBUTING.md](../CONTRIBUTING.md#logging). A service reads its levels from `RUST_LOG`, a list of `target=level` with a bare level for every other target, so `RUST_LOG=money_service=debug,info` turns on the `DEBUG` lines of money-service without a new image. The level decides which lines are written and nothing else: at `RUST_LOG=warn` a service still sends the spans of its requests.

With Compose, write the variable into a second file for one service and recreate only that container. `build/` is ignored by git:

```sh
printf 'services:\n  money-service:\n    environment:\n      RUST_LOG: money_service=debug,info\n' > build/log-level.yaml
docker compose -f infra/docker/compose.yaml -f build/log-level.yaml up -d --no-deps money-service
```

`cd infra/docker && docker compose up -d --no-deps money-service` puts the default back.

On Kubernetes, add the variable to `env` in `deploy/envs/<env>/service/<service>.yaml`. Argo CD syncs the change and replaces the pod. `kubectl set env` does not last, because Argo CD heals what differs from Git. In `deploy/envs/local` the gate requires the same environment as `compose.yaml`, so for the local cluster add the same line to the service's `environment` in `infra/docker/compose.yaml`, run `make k8s-up`, and remove both lines afterwards.

## Database connections

Every service that has a database reads its address from `DATABASE_URL` and its password from `DATABASE_PASSWORD`. The query of the URL says whether the connection is encrypted:

| `DATABASE_URL` | Connection |
| --- | --- |
| no `sslmode` | TLS when the server offers it, without a check of its certificate, and no TLS otherwise. The Compose stack and the local cluster run a PostgreSQL without TLS, so their connections stay as they were |
| `?sslmode=verify-full&sslrootcert=<file>` | TLS only, and the certificate of the server must come from an authority in `<file>` and name the host of the URL. An environment whose database is outside the cluster uses this, decision [0037](decisions/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md) |
| `?sslmode=disable` | never TLS |

A service whose database presents a certificate that does not pass the check ends its start at once and does not wait as it does for a database that is not up yet.

## membership-service

Members of the customer site: sign up, look-up, edits and the customer tokens.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `membership`, table `membership` |
| Calls | none |
| Called by | `banking-service`, `money-service`, `remittance-service`, `payment-service`, `money-aggregation-service`, `money-query-service`, `gateway` |
| Kafka | none |
| Other stores | Vault, KV version 2 mount `kv-v1/data/encrypt`, secret `dbkey`, field `key`, read once at startup |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `VAULT_ADDR`, `VAULT_TOKEN`, `CUSTOMER_ACCOUNTS_URL`, `CUSTOMER_ACCOUNTS_REALM`, `CUSTOMER_ACCOUNTS_CLIENT_ID`, `CUSTOMER_ACCOUNTS_CLIENT_SECRET`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. Secrets are `DATABASE_PASSWORD`, `VAULT_TOKEN`, which is `VAULT_MEMBERSHIP_TOKEN` and may only read `dbkey`, and `CUSTOMER_ACCOUNTS_CLIENT_SECRET`. `CUSTOMER_ACCOUNTS_REALM` is `customer` and `CUSTOMER_ACCOUNTS_CLIENT_ID` is `jaypay-membership-service` unless set. |

The other services call `GET /memberships/{membershipId}` to check that a member exists and is valid. money-query-service uses the same call to read the member's address. money-aggregation-service calls `GET /memberships/address/{addressName}` to list the members at one address.

The code is in `backend/services/membership-service`. The top-up saga of money-service reads the member from `GET /memberships/{membershipId}`, which answers 404 for a member that does not exist and `valid` for one that does. The first migration is the Java 0.9.0 schema with `if not exists`, and it leaves `flyway_schema_history` as it is, because the Java image takes such a database over at version 1 and runs `V2` again without harm. The service takes member ids from `membership_seq` in blocks of 50 the way Hibernate does, so the Java image and the Rust version can run on one database without taking the same id. `tests/java_schema.rs` starts the Java image of 0.9.0 with Vault and a stand-in for Keycloak on the same database, and checks that each version starts on the database the other left, reads the emails the other encrypted, and answers the same members and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

### What it does

- A sign-up through the customer site with `corp: true` answers 403 `CORPORATE_BY_STAFF` and stores nothing, because the staff makes a member corporate with the edit below, see decision [0028](decisions/0028-the-staff-makes-a-member-corporate.md).
- Sign-up stores a member with a name, an email, an address and a corporate flag, and creates the member's account in the Keycloak realm `customer` with the email as the username, the password of the request and the member id as the attribute `membership_id`. The member is stored first, in a transaction of its own, and removed when Keycloak refuses the account or cannot be reached. When the request for the account gets no answer, the service looks for an account that names the member: found, the sign-up went through, not found, the member is removed. When the lookup gets no answer either, the member stays, because the account may name it. No database connection is held during the Keycloak calls. A new member is always valid. Decisions [0044](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0044-customers-sign-in-through-keycloak.md) and [0050](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0050-member-stored-before-its-account.md).
- The service gets a token for the Admin API with the client `jaypay-membership-service` and its secret, whose service account may manage the users of the realm and nothing else. It neither stores nor logs the password.
- The email is encrypted with AES-GCM before it is stored and decrypted on every read. The key comes from Vault. When Vault does not answer, refuses the token or holds no `key` field at startup, the service reads again once a second for up to 120 seconds and then fails to start, see decisions [0029](decisions/0029-membership-service-waits-30-seconds-for-the-key-in-vault.md) and [0039](decisions/0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md).
- The service issues and checks no tokens. Customers sign in at Keycloak, and the gateway checks the token.
- `GET /memberships/{membershipId}` answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site, which the gateway marks with `X-JayPay-Customer-Site`, names another member in `X-JayPay-Member-Id` or no member. A request without the mark, which is how the other services and the admin console call, is answered as before.
- `GET /memberships/{membershipId}/name` answers any caller with `membershipId`, `name` and `corp` of a valid member, so the customer site can show whom money goes to. A member that does not exist or is not valid answers 404 `MEMBERSHIP_NOT_FOUND`. It carries neither the email nor the address and decrypts nothing. Decision [0046](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0046-another-member-is-shown-only-the-name.md).
- `GET /memberships/merchants` lists the valid corporate members, the ones payment-service accepts as a merchant, with the same three fields, ordered by name.
- `GET /memberships` lists the members for the admin console, newest first, one page at a time. Each member carries `membershipId`, `name`, `corp` and `valid`, and neither the email nor the address, which only `GET /memberships/{membershipId}` shows. `search` of digits only finds the member with that id, and any other `search` finds the members whose name holds it, without regard to case and with `%` and `_` taken as they are. The email is stored encrypted, so it cannot be searched. `page` counts from 0, and `size` is 20 unless given and at most 100. The answer adds `page`, `size` and `total`, the number of members that match. A request of the customer site answers 403 `NOT_YOUR_MEMBERSHIP`, whatever member it names, and the customer site has no route to it.
- An edit replaces the name, email, address, valid flag and corporate flag. It first changes the email, the username and the first name of the Keycloak account that names the member, and changes the member only when Keycloak took that change. A member without an account, from before 0.7.0, is changed alone.

### Endpoints

- `POST /memberships` signs a member up. It answers 400 `NAME_REQUIRED`, `EMAIL_REQUIRED`, `PASSWORD_REQUIRED` or `ADDRESS_REQUIRED` when that field is missing or blank, 400 `NAME_TOO_LONG` or `ADDRESS_TOO_LONG` for more than 255 characters, 400 `EMAIL_MALFORMED` for an email that is not of the form `name@domain.tld`, 400 `PASSWORD_REFUSED` with the rule the password breaks, 409 `EMAIL_TAKEN` for an email that has an account, 503 `ACCOUNTS_NOT_AVAILABLE` when Keycloak cannot be reached and nobody was signed up, 503 `ACCOUNT_NOT_CONFIRMED` when it is not known whether Keycloak created the account, and 500 `ACCOUNTS_REFUSE_THE_SERVICE` when Keycloak refuses membership-service itself.
- `GET /memberships` returns one page of the members, searched by name or member id, without their email or address.
- `GET /memberships/{membershipId}` returns one member, or answers 404 when the id names no member.
- `GET /memberships/{membershipId}/name` returns the name and the corporate flag of a valid member.
- `GET /memberships/merchants` returns the id, the name and the corporate flag of every valid corporate member.
- `GET /memberships/address/{addressName}` returns the members at one address.
- `PUT /memberships/{membershipId}` edits a member. It answers 400 `MEMBERSHIP_ID_REQUIRED`, `NAME_REQUIRED`, `EMAIL_REQUIRED` or `ADDRESS_REQUIRED` when that field is missing or blank, 400 `NAME_TOO_LONG` or `ADDRESS_TOO_LONG` for more than 255 characters, 400 `EMAIL_MALFORMED`, 400 `MEMBERSHIP_MUST_STAY_VALID` for `valid: false`, 409 `EMAIL_TAKEN` for an email that another account has, and the 503 and 500 answers of the sign-up when Keycloak does not take the change. None of these changes the member, and the same edit sent again settles a 503.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- `PUT /memberships/{membershipId}` edits the member named by `membershipId` in the request body and ignores the id in the path.
- When the request for the account of a sign-up and the lookup after it both get no answer, the member stays and may have no account. Nothing removes it later.
- When a lookup finds no account while Keycloak still works on the request that timed out, that account stays without a member once Keycloak finishes it.
- When the account of an edit was changed and the member then cannot be stored, the two differ until the same edit is sent again.
- The column `refresh_token` is no longer written and is not removed yet, decision [0041](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0041-schema-changes-only-go-forward.md).
- A search of `GET /memberships` by name reads the whole table, because no index covers a part of the name.

## banking-service

Registered bank accounts and firm banking requests against a fake bank.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `banking`, tables `registered_bank_account` and `bank_transfer` |
| Calls | `membership-service` |
| Called by | `money-service`, `payment-service`, `remittance-service`, `gateway` |
| Kafka | none |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `SERVICE_MEMBERSHIP_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

banking-service calls membership-service for the member check before it registers an account.

The code is in `backend/services/banking-service`. The steps of the top-up saga reach it over HTTP, see decision [0010](decisions/0010-saga-steps-call-other-services-over-http.md): `POST /banking/info` answers the account check, `POST /banking/firmbanking/recharge` sends the charge and `POST /banking/firmbanking/recharge/rollback` sends it back. The gateway routes neither of the two. A new account gets a random UUID as `aggregate_identifier`, the column where the Java version kept the id of its aggregate. The first migration is the Java 0.9.0 schema with `if not exists`, and it leaves `flyway_schema_history` as it is, because the Java image takes such a database over at version 1. The service takes account ids from `registered_bank_account_seq` in blocks of 50 the way Hibernate does, so the Java image and the Rust version can run on one database without taking the same id. `tests/java_schema.rs` starts the Java image of 0.9.0 with a stand-in for membership-service on the same database, and checks that each version starts on the database the other left, reads the accounts and transfers the other stored, and answers the same accounts, transfers and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

### What it does

- Registering an account checks the member, asks the fake bank whether the account exists, and stores the account. The `-eda` variant skips the two checks and stores the account before it answers.
- banking-service owns the company account, `COMPANY_BANK_NAME` and `COMPANY_BANK_ACCOUNT_NUMBER` in `backend/services/banking-service/src/lib.rs`. Every top-up charge goes into it, and every remittance and payout leaves it. No other service names it.
- A firm banking request moves money from the company account to another account once per `requestId`. `POST /banking/firmbanking/request` takes `requestId`, `toBankName`, `toBankAccountNumber` and `moneyAmount`, and ignores a source account in the request. A transfer stored before the company account had one owner, with the same id, receiver and amount, is answered as a repeat of that request. `requestId` is 1 to 64 letters, digits, `-` or `_`, and `moneyAmount` is a whole number from 1 to `AMOUNT_MAX`, 10000000. A bad id, amount or account answers 400 with `INVALID_REQUEST_ID`, `INVALID_AMOUNT` or `INVALID_BANK_ACCOUNT`.
- The first request with an id stores a `bank_transfer` row as `PENDING` through `INSERT ... ON CONFLICT (request_id) DO NOTHING` and commits it before the bank is asked. The request then takes the lease of the row, a time in the column `sending_until` that one `UPDATE` sets 30 seconds ahead only while the row is `PENDING` and the column is empty or past, and commits that too. Only the request that got the lease sends the transfer to the bank under that id, and no transaction and no connection of the pool is held while the bank answers. The bank's answer moves the row to `SUCCEEDED` or `FAILED` once, in a transaction of its own, and clears the lease. The `UPDATE` that takes the lease also sets `asked_at` to the time and adds one to `asks`, and neither is cleared afterwards: a `PENDING` row with `asks` 0 was never sent to the bank, and for one with `asks` above 0 a request set out to ask the bank, last at `asked_at`, and the answer is not known. So a request that stops after the bank was asked, because the process ended or the caller closed the connection, leaves a `PENDING` row with a lease, decision [0053](decisions/0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md).
- A repeated request with the same content answers with the stored result and sends nothing. A copy that arrives while another request holds the lease looks at the row every 50 ms for up to 5 seconds: it answers the result once the row has one, sends the transfer itself once the lease is free or past, and otherwise answers as it does when the bank did not answer. A request that reuses an id for another transfer answers 409 with `REQUEST_ID_REUSED`.
- When the bank does not answer, or takes longer than 10 seconds, the row stays `PENDING`, the lease is given back, and the request answers 503 with `TRANSFER_NOT_CONFIRMED`. Sending the same request again asks the bank again under the same id, at once after no answer and after the lease ran out when the request before it stopped. This relies on the bank deduplicating a transfer by its request id, the way a firm banking transaction number works. The fake bank keeps that memory in the process.
- The answer carries the request with `transferStatus` `SUCCEEDED` or `FAILED`.
- In the money top-up saga, `POST /banking/info` checks the account. `POST /banking/firmbanking/recharge` names the member's account and sends the transfer to the company account under the request id `recharge-<rechargeRequestId>`. `POST /banking/firmbanking/recharge/rollback` sends the amount back under `recharge-<rechargeRequestId>-refund` only when the charge landed, and first records the charge id as cancelled, so a charge the bank never confirmed cannot land later. The charge and the refund are each recorded and sent as a firm banking request is, with a row committed before the bank is asked and a lease, so a rollback that stops leaves the row of the transfer it was sending. It answers `FINISHED` when the refund landed or no charge landed, `UNCONFIRMED` when the bank did not answer the refund or still does not answer the charge, or when another request is still sending either of them, and `REFUSED` when the bank refused the refund. A rollback sent again asks the bank again under the same refund id, so the refund lands once, and a refused refund stays refused without asking the bank again. banking-service logs a refused refund as an error.
- `tests/interrupted.rs` holds the bank, closes the connection of the caller and finds the row `PENDING`. `tests/failpoints.rs` stops the process, with the Cargo feature `failpoints` that no image is built with, at the fail points of `banking_service::failpoints`: `transfer-before-bank`, `transfer-after-bank` between the answer of the bank and the commit of it, and `transfer-after-settle`. It does so for a firm banking request, a charge and a rollback, and checks that the row is there, that the same request sent again after the lease ends in the right state, and that the bank was asked at most twice, with the same transfer under the same id.
- `backend/services/banking-service/src/adapter/bank.rs` is the fake bank. It reports every account as valid, refuses a transfer from or to an account number that ends in `-refused`, and accepts every other transfer.

### Endpoints

- `POST /banking/account/register` registers a bank account for a member.
- `POST /banking/account/register-eda` registers a bank account without the member and bank checks and returns no body.
- `GET /banking/account/{membershipId}` returns the registered account of a member, or 404 when the member has no registered account.
- `POST /banking/info` asks the fake bank whether an account is valid.
- `POST /banking/firmbanking/request` sends a bank transfer once per request id and returns its result.
- `POST /banking/firmbanking/recharge` takes `rechargeRequestId`, `fromBankName`, `fromBankAccountNumber` and `moneyAmount`, sends the charge of a top-up into the company account under `recharge-<rechargeRequestId>`, and answers the company account with `status` `0` when the bank confirmed it, `1` when the bank refused it or a rollback came first, and `2` when the bank did not answer. The same request sent again answers the stored result, and another charge under the same id answers 409 `REQUEST_ID_REUSED`. `rechargeRequestId` is 1 to 48 letters, digits, `-` or `_`, so that the refund id fits in 64.
- `POST /banking/firmbanking/recharge/rollback` takes `rechargeRequestId`, sends the charge back under `recharge-<rechargeRequestId>-refund`, and answers `outcome` `FINISHED`, `UNCONFIRMED` or `REFUSED`.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- The fake bank accepts every account and every transfer to an account number that does not end in `-refused`. It forgets the transfers it answered when banking-service restarts.
- A transfer left `PENDING` stays that way until the same request is sent again. Nothing retries it in the background.
- A transfer whose request stopped while it held the lease cannot be asked again for up to 30 seconds. Until then the same request answers `TRANSFER_NOT_CONFIRMED`, a charge `2` and a rollback `UNCONFIRMED`, after waiting up to 5 seconds.
- The bank is asked a second time under the same id when a request stops after the bank answered and before the answer is committed, or when a process stalls for longer than the 20 seconds between the wait for the bank and the end of the lease. Only the bank's deduplication by request id keeps the money from moving twice then.
- `asks` counts a request that took the lease and stopped before it reached the bank as an ask, so a `PENDING` row with `asks` above 0 says that the bank may have been asked, not that it was.
- Firm banking requests from before the `bank_transfer` table stay in the old `request_firm_banking` table, which banking-service no longer reads.
- `POST /banking/account/register` answers 200 with an empty body when the member is not valid or the fake bank does not confirm the account.

## money-service

Wallet balances, the two ways to top a wallet up, and the ledger of every change of a balance and every payout.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `money`, tables `wallet`, `wallet_change`, `ledger_entry`, `ledger_line`, `payment_refund`, `durably_outbox`, `durably_inbox`, `durably_deadline`, `durably_event` and `durably_saga` |
| Calls | `membership-service`, `banking-service` |
| Called by | `remittance-service`, `payment-service`, `money-aggregation-service`, `gateway` |
| Kafka | Produces `jaypay.flow.events`, one record for each step of a saga top-up, and `jaypay.wallet.recharged`, one record for each credited top-up |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_BANKING_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

money-service calls `GET /memberships/{membershipId}` on membership-service for the member check of a synchronous top-up and of a saga top-up. It calls `GET /banking/account/{membershipId}` on banking-service to find the registered account before a saga top-up, and `POST /banking/info`, `POST /banking/firmbanking/recharge` and `POST /banking/firmbanking/recharge/rollback` for the steps of the saga.

The code is in `backend/services/money-service`. An amount is at most `AMOUNT_MAX`, 10000000, a constant in `src/lib.rs`, where the Java version read `MONEY_AMOUNT_MAX`. `POST /money/create-member-money` stores a new wallet with a random UUID as `aggregate_identifier`, the column where the Java version kept the id of its aggregate, and keeps the identifier of a wallet that already has one. `POST /money/member-money` answers the wallets in the order of `member_money_id`. The first migration is the Java 0.9.0 schema with `if not exists`. It creates the ledger tables and writes the opening entries of `V2` only when `ledger_entry` does not exist, and it writes a Flyway baseline at version 3 when `flyway_schema_history` holds no row, so the Java image starts on a database that Rust made or that 0.7.0 left without running `V2` on it, see decision [0011](decisions/0011-money-service-leaves-a-flyway-baseline-at-version-3.md). The second migration adds the tables `durably_outbox`, `durably_inbox`, `durably_deadline` and `durably_saga` of the durably crates. `tests/java_schema.rs` starts the Java image of 0.9.0 without a Kafka broker and with a stand-in for membership-service on the same database, and checks that each version starts on the database the other left, the schema of 0.7.0 among them, reads the wallets, changes and entries the other stored, and answers the same changes, payouts, reconciliations and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone. The Java image answers `POST /money/increase-eda` there only with a refusal, a repeat or 503 `REGISTERED_ACCOUNT_NOT_CONFIRMED`, so the test compares those answers and `tests/recharge_saga.rs` checks the saga. `tests/network_faults.rs` puts Toxiproxy, in a container started by Testcontainers, between money-service and the code of banking-service, which runs in the test on a database of its own with a bank that records every transfer. It loses the answer of the charge, loses the answer of the charge and then of the rollback, delivers the answer of the charge only after the deadline passed, and resets the connection. Each test first checks that the top-up does not go on while the fault lasts, then removes the fault and checks that the bank moved the charge once and the refund at most once, that the wallet was credited at most once, that the top-up ended without a review and that the ledger reconciles with nothing in suspense.

money-service runs the top-up saga on the durably crates, see decision [0012](decisions/0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md). `POST /money/increase-eda` looks the registered account up and starts the saga in the transaction that records the wallet change as running. Each call of a step is a row of `durably_outbox`, which four dispatchers in each instance send, and a call that fails or gets no answer is sent again after 1 second, doubling up to 60 seconds, until the service answers. The answer moves the saga once, however many instances got it. The deadline and the rollback waits are rows of `durably_deadline` that any instance runs once they are due, so a top-up still settles after every instance restarted, and no sweep runs. The row of a saga stays in `durably_saga` for 30 days after it ended, and a message in `durably_inbox` for 30 days after it arrived: every hour each instance deletes what is older, 1000 rows at a time, see decision [0022](decisions/0022-ended-sagas-and-handled-messages-are-kept-30-days.md). A repeat of a top-up that old still answers its first result, because `wallet_change` keeps the request. When the bank confirmed the charge, the saga adds the amount and, in the same transaction, writes a message to `durably_outbox` that a dispatcher sends to the Kafka topic `jaypay.wallet.recharged`, keyed by the member, with `rechargingRequestId`, `membershipId`, `amount`, `rechargedAt` and `messageId`. A message can reach the topic twice, both times with the same `messageId`, see decision [0013](decisions/0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md). money-service sends every flow step of a top-up to `jaypay.flow.events` itself, with `service` `money-service`, and a step of the saga continues the trace of the request that started it.

`tests/failpoints.rs` names the place where a process dies. With the Cargo feature `failpoints`, which only the tests turn on and no image is built with, the `fail-parallel` crate stops a process at the fail points of `durably_outbox::failpoints` and `durably_saga::failpoints`, listed in the README of each crate, and at those of `money_service::failpoints`: `recharge-before-call` and `recharge-after-call` around the call of a step, `recharge-before-commit` and `recharge-after-commit` around the commit of its answer, and `money-before-commit` and `money-after-commit` around the commit of a request. The tests stop the process at each of them while it sends the charge, sends a rollback the bank refuses, runs the deadline or takes the request, let another process go on, and check that the wallet is credited once, that the charge and the rollback reach banking-service under the one request id at most twice, and that the saga ends or the top-up waits for a review.

`tests/orders_of_events.rs` is a property test of the `proptest-state-machine` crate against a real PostgreSQL and a bank that keeps its own books. Each case draws up to 30 events: a top-up, its repeat, a payment through `POST /money/decrease` in up to three copies at once, its repeat, two payments of one member at once, a request whose process dies around its commit, a worker that sends some steps, a worker that dies at a fail point drawn from all of them, a worker that stalls in a call to the bank before or after the bank acted while another worker takes its step over or the deadline passes, so that its answer comes late and after the other, leases that expire, retries and deadlines that come due, a deadline worker that dies, and a bank that confirms, refuses, answers unconfirmed, does not answer, or acts and loses its answer, for the charge and for the refund. After every event it checks that every ledger entry balances, that the ledger and the wallet agree for every member, that money is conserved in the ledger, that no wallet is below zero, that no entry debits a wallet twice, and that the bank charged and refunded each request at most once. Then the bank answers again, every request is repeated and the workers run until nothing waits, and it checks that every saga ended or reached review, that a top-up credited the wallet exactly when the bank kept the charge, that each wallet holds its opening balance plus the top-ups that succeeded minus the payments answered as debited, and that what the bank charged, less what it refunded and the fees, is in the wallets, the payables and the top-ups in review. A failure names the invariant, prints the wallets, the wallet changes, the ledger lines, the sagas and the books of the bank of the shortest order that breaks it, that order, and the command that repeats the run: `PROPTEST_RNG_SEED=<seed> PROPTEST_CASES=<cases> cargo test -p money-service --test orders_of_events`, run in `backend/`. `make verify` runs 24 cases with a new seed each time, and `PROPTEST_CASES=1000` runs more. The test writes no `proptest-regressions` file, because the seed repeats the run.

### What it does

Every change of a balance takes a JSON body with `requestId`, `targetMembershipId` and `amount`, except a refund, which takes `requestId` and `refundedRequestId`.

- `amount` is a whole number from 1 to 10000000. Any other amount answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.
- `requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id records a `wallet_change` row under it. A repeated request answers with the result of the first and changes nothing. A request that reuses an id for another member, direction or amount answers 409 with `{"error":"REQUEST_ID_REUSED"}`. A missing or malformed id answers 400 with `{"error":"INVALID_REQUEST_ID"}`.
- `wallet` holds one row per member, a unique `membership_id`, and a `bigint` balance that a check constraint keeps at or above 0. An increase is one `INSERT ... ON CONFLICT DO UPDATE` that adds the amount, so concurrent top-ups all count and a first top-up creates the only row. A decrease is one `UPDATE ... WHERE balance >= amount`, so it fails instead of going below 0.
- The answer carries `moneyChangingRequestId`, the request id, `moneyChangingType` `1` for an increase or `2` for a decrease, `moneyChangingResultStatus` `1` for success, `2` for failure, `0` while a saga top-up is still running, or `3` for a saga top-up whose rollback banking-service never confirmed, and `amount`.

- `POST /money/increase` checks the member and adds the amount to the balance. A member without a wallet gets one. A member that does not exist or is not valid answers with the status `2`.
- `POST /money/decrease` checks the member and takes the amount from the balance. A balance lower than the amount answers with the status `2` and stays as it was. A decrease that also names `merchantId`, a member number, and `fee`, a whole number from 0 to the amount, is a payment to that merchant in the ledger. Another fee answers 400 with `{"error":"INVALID_FEE"}` and writes nothing. payment-service sends both. A decrease with `"bankTransfer":true` is money that leaves for a bank account, and waits in the bank transfer clearing until the bank confirms it. remittance-service sends it for a remittance to a bank account.
- `POST /money/refund` gives back a decrease that succeeded, whatever the state of the member is now. `refundedRequestId` is the request id of that decrease, and money-service adds its amount to the wallet of its member without asking membership-service, as the increase `1`. A repeated `requestId` answers with the first result. A refund that names no decrease that succeeded, or a decrease that another `requestId` already refunded, answers 409 with `{"error":"NOT_REFUNDABLE"}` and writes nothing. The `wallet_change` row of a refund keeps the refunded id in the unique column `refunded_request_id`, so a decrease is refunded once. A refund that 0.4.0 refused as an increase for a member that was not valid, and stored under the same `requestId`, is applied when it comes back as a refund.
- When membership-service does not answer, or answers with neither a member nor 404, `POST /money/increase` and `POST /money/decrease` answer 503 with `{"error":"MEMBERSHIP_NOT_CONFIRMED"}` and record nothing under the request id. Sending the same request again checks the member again and applies the change once.
- `POST /money/increase-eda` records the request as running, starts the saga with the request id as `rechargingRequestId`, and answers at once with the wallet change. A repeated request id sends nothing and answers with the current status. A member without a registered bank account, which banking-service answers with 404, fails at once with the status `2`. When banking-service does not answer, or answers with neither an account nor 404, the request answers 503 with `{"error":"REGISTERED_ACCOUNT_NOT_CONFIRMED"}`, records nothing under the request id and starts no saga. Sending the same request again looks the account up again and tops up once.
- The saga checks the member, then the bank account, sends the charge, and adds the amount to the balance once, only when the bank confirmed the charge. After it added the amount, it writes the top-up to `jaypay.wallet.recharged`, which money-query-service counts. A member that does not exist or is not valid, an account that fails the check, or a charge the bank refuses ends the wallet change as `2` and moves no money. A 4xx answer to the charge counts as a refused charge, and a 4xx answer to the rollback as a refused refund. A saga that is not finished within 60 seconds ends the wallet change as `2`. When the charge was sent by then, the saga sends the rollback, which refunds the charge if it landed. A deadline that passes before the charge was sent ends the wallet change without a rollback. When the wallet change is no longer running as the charge lands, the saga rolls the charge back too. The saga sends the rollback again when banking-service has not confirmed it after 30 seconds, and doubles the wait after each send. The saga ends only on `FINISHED`, which banking-service answers when the bank confirmed the refund. After five sends it logs an error, stores the wallet change as `ROLLBACK_UNCONFIRMED`, answered as `3`, records the amount in the ledger as debit `BANK`, credit `RECHARGE_SUSPENSE` of that top-up, and keeps asking the bank: it sends the rollback again after 5 minutes and doubles the wait after each send, 9 sends over about 21 hours. A `FINISHED` answer records the reverse entry, stores the wallet change as `2` again and ends the saga. When no such answer came 5 minutes after the last send, the saga sets `wallet_change.review_needed_at` and ends with the amount still in `RECHARGE_SUSPENSE`, for a person to settle. When the bank refused the refund, the saga does that at once, because sending the rollback again gets the same refusal. See decision [0048](decisions/0048-a-recharge-with-an-unconfirmed-rollback-is-asked-again-and-held-in-suspense.md). banking-service refunds a charge once however many rollbacks arrive.
- `POST /money/create-member-money` creates a wallet with the balance 0, or gives an identifier to the wallet that a top-up already created. A wallet keeps the first identifier it got.
- Every change of a balance appends an event to the stream `wallet` / `<membershipId>` of `durably_event`, in the transaction of the change, see decision [0035](decisions/0035-a-wallet-records-an-event-for-each-reason-its-balance-changes.md). The `wallet` row stays the source of the balance until [#159](https://github.com/chrysaor/jaypay-rs/issues/159). A change that is refused, and a request that is repeated, append nothing. The id of an event comes from its name and its request id, so a request that is in the stream cannot change the wallet a second time.

  | Event | When | Payload |
  | --- | --- | --- |
  | `wallet-opened` | The row of the wallet is created, by `create-member-money` or by the first increase | none |
  | `wallet-balance-imported` | Before the event of a change, when the balance is not the one the last event left, which is the case for every wallet filled before 0.13.0 and after a pod of an earlier release changed it | `balance`, the balance before the change |
  | `wallet-charged-from-bank` | The saga credited a top-up that the bank charged to the account of the member | `requestId`, `amount` |
  | `wallet-topped-up` | A direct top-up, `POST /money/increase`, which charges no bank account | `requestId`, `amount` |
  | `wallet-remittance-received` | The credit of a remittance | `requestId`, `amount` |
  | `wallet-refunded` | `POST /money/refund` | `requestId`, `refundedRequestId`, `amount` |
  | `wallet-withdrawn` | A decrease without a merchant and without `bankTransfer` | `requestId`, `amount` |
  | `wallet-transferred-to-bank` | A decrease with `"bankTransfer":true` | `requestId`, `amount` |
  | `wallet-paid` | A decrease with `merchantId` | `requestId`, `merchantId`, `amount` |

  A balance is the `balance` of the last `wallet-balance-imported`, or 0, plus and minus the amounts after it. `wallet.recorded_balance` holds the balance that the last event left and is null for a wallet without events. No event holds a balance after the change or anything about the member but the number in the stream.
- `GET /ledger/wallet-events/mismatches` answers `mismatchedWalletCount`, the number of wallets whose events do not add up to their `recorded_balance`. It is 0 unless an event or the column was changed by hand. `make smoke` fails when it is not 0. The Java version has no such endpoint, so it is not in `docs/api-contract.md`.
- `POST /money/member-money` returns the wallets of a list of member ids. money-aggregation-service uses it to read balances.

The ledger is double-entry, with six kinds of account: the wallet of each member, the payables of each merchant, the fee revenue, the bank, which is the one company account that banking-service owns ([0020](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0020-company-account-owned-by-banking-service.md)), and two clearing accounts for money the bank has not confirmed. The direct top-up clearing holds the top-ups that no bank transfer brought, and the bank transfer clearing holds the bank transfers and payouts the bank has not confirmed or refused. Each item of a clearing account is owned by the key of the entry that opened it ([0057](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0057-ledger-clearing-accounts.md)). An entry is a row of `ledger_entry` under a unique key and its lines in `ledger_line`, each with an account and an amount that is positive for a debit and negative for a credit. The lines of an entry add up to 0, and an entry is written in the same transaction as the wallet change it records, so the two cannot part. Decision [0052](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0052-double-entry-ledger-in-money-service.md).

| Event | Entry | Key |
| --- | --- | --- |
| An increase that is not the credit of a remittance, a direct top-up | debit the direct top-up clearing, credit the wallet | the request id |
| A saga top-up the bank confirmed, or the credit of a remittance, an increase `remittance-<id>-increase` whose debit `remittance-<id>-decrease` credited the bank by the same amount | debit the bank, credit the wallet | the request id |
| A decrease without a merchant, such as the debit of a remittance to a member | debit the wallet, credit the bank | the request id |
| A decrease with `"bankTransfer":true`, the debit of a remittance to a bank account | debit the wallet, credit the bank transfer clearing | the request id |
| `POST /ledger/transfers/confirm` for a decrease that credited the bank transfer clearing | debit the bank transfer clearing, credit the bank | `confirmed:<request id>` |
| A decrease with `merchantId` and `fee`, the debit of a payment | debit the wallet by the amount, credit the payables of the merchant by the amount less the fee, credit the fee revenue by the fee | the request id |
| A refund | the lines of the entry of the refunded decrease, reversed, or debit the bank and credit the wallet for a decrease that has no entry | the request id of the refund |
| A payout, sent by payment-service before it sends the transfer | debit the payables of the merchant, credit the bank transfer clearing | `payout:<paymentId>` |
| `POST /ledger/payouts/confirm`, sent by payment-service once the bank confirmed the payout | debit the bank transfer clearing, credit the bank | `confirmed:payout:<paymentId>` |
| The migration `V2`, once for each wallet with a balance | debit the bank, credit the wallet by the balance | `opening:<membershipId>` |
| A payout recorded before 0.15.0 of a payment whose debit had no entry that credited the payables of its merchant, such as a payment taken before `V2`, and the migration `V3` for each payout recorded before it. Nothing writes it any more, see decision [0063](decisions/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md) | debit the bank, credit the payables of the merchant by the payout | `opening:payment:<paymentId>` |

- `POST /ledger/payouts` takes `{"paymentId":"<payment number>","debitRequestId":"<request id of the debit>","merchantId":"<member number>","amount":<payout>,"fee":<fee>}` and records the payout once. `fee` may be left out or null, and is then not compared. A fee that is not a whole number from 0 to 10000000 answers 400 `INVALID_FEE`. The payout is recorded only when the entry under `debitRequestId` is the debit of a payment, which debits a wallet and credits the payables of a merchant or the fee revenue, that credits the payables of this merchant by `amount` and the fee revenue by `fee`, so a payout never takes the payables below zero and never pays a payment the ledger does not hold. Otherwise it answers 409 and writes nothing: `PAYMENT_DEBIT_NOT_IN_LEDGER` when the ledger holds no such debit, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT` when the debit credited only the payables of another merchant, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` when it credited the payables of this merchant by another amount, and `PAYMENT_DEBIT_OF_ANOTHER_FEE` when it credited the fee revenue by another fee. Each refusal is logged at `INFO` with the payment, the debit and the merchant. A payout that is already recorded is answered before the debit is read, so one recorded with an opening entry before 0.15.0 is still repeated and confirmed. The same payment sent again answers the same and writes nothing, and the same payment with another merchant or amount answers 409 with `{"error":"PAYOUT_RECORDED_OTHERWISE"}`. A bad payment id answers 400 `INVALID_PAYMENT_ID`, and a bad `debitRequestId` answers 400 `INVALID_REQUEST_ID`. An optional `offset`, a whole number from 0 to `amount`, keeps that much of the payout back for what the merchant owes for refunds after its payouts: the payables go down by `amount`, `MERCHANT_RECEIVABLES:<merchantId>` by `offset` and the bank transfer clearing takes only `amount - offset`, the amount sent, a line of 0 left out. Another offset answers 400 `INVALID_OFFSET`, and an offset over what the merchant owes answers 409 `OFFSET_OVER_THE_RECEIVABLE`, checked under a lock of the receivable of the merchant. A payout that sends 0 is confirmed without a line, see decision [0072](decisions/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md).
- `POST /ledger/refunds` takes `{"paymentId":"<payment number>","refundId":"<refund number>","debitRequestId":"<request id of the debit>","payerId":"<member number>","merchantId":"<member number>","amount":<amount>,"fee":<fee given back>}` and records one entry under the key `refund:<paymentId>:<refundId>`: the payables of the merchant down by `amount - fee`, the fee revenue down by `fee`, and the wallet of the payer up by `amount`, a line of 0 left out. A row of `payment_refund` keeps the fields. It checks the refund against the debit under `debitRequestId` less the refunds of the payment before it, and otherwise answers 409 and writes nothing: `PAYOUT_RECORDED` once a payout of the payment is recorded and `afterPayout` is not true, `PAYMENT_REFUNDED_OTHERWISE` when `/money/refund` gave the debit back whole, `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_PAYER`, `REFUND_OVER_THE_PAYMENT` and `REFUND_OVER_THE_FEE`, and `NO_WALLET_TO_RECEIVE` when the payer can no longer receive money. A payer that membership-service cannot confirm answers 503 `MEMBERSHIP_NOT_CONFIRMED`. The same refund sent again answers the same, `paymentId`, `refundId`, `entryKey`, `amount` and `fee`, and writes nothing, and with other fields 409 `REFUND_RECORDED_OTHERWISE`. A bad `refundId` answers 400 `INVALID_REFUND_ID`, and a fee that is not a whole number from 0 to the amount 400 `INVALID_FEE`. A payout recorded after refunds carries only what is left of the payables of the payment. A refund with `"afterPayout":true` comes after the payout started, so it debits `MERCHANT_RECEIVABLES:<merchantId>` by `amount - fee` instead of the payables and is taken whether or not the payout is recorded yet, and `payment_refund.after_payout` keeps the flag. Only payment-service calls it, see decisions [0070](decisions/0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) and [0072](decisions/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md).
- `POST /ledger/payouts/confirm` takes `{"paymentId":"<payment number>"}` and moves the payout from the bank transfer clearing to the bank once, answering with the request. A payout that was not recorded answers 409 `PAYOUT_NOT_RECORDED` and writes nothing. A payout recorded before the clearing accounts already credited the bank, so it moves nothing.
- `POST /ledger/transfers/confirm` takes `{"requestId":"<request id of the decrease>"}` and moves a bank transfer from the bank transfer clearing to the bank once, answering with the request. A decrease that did not credit the bank transfer clearing, or that the ledger does not hold, moves nothing. A transfer the bank refused stays in the clearing until its refund reverses it.
- `GET /ledger/reconciliation` answers `bank`, `wallets`, `merchantPayables`, `merchantReceivables` and `feeRevenue`, the balance of each kind of account in its own sign, `walletBalances`, the sum of the `wallet` table, `directTopUpClearing` and `bankTransferClearing`, and `difference`, which is `bank + directTopUpClearing.balance - bankTransferClearing.balance - walletBalances - merchantPayables + merchantReceivables - feeRevenue` and 0 when every wallet change went through the ledger. A clearing account answers `balance` in its own sign, debit for the direct top-ups and credit for the bank transfers, `items`, the count of its open items, and `oldestItemAgeSeconds`, the age of the oldest open item, or null when none is open. A balance in a clearing account is no difference, so it does not stop the payouts. `unbalancedEntries` counts the entries whose lines do not add up to 0, `mismatchedWalletCount` counts the wallets whose balance differs from their account in the ledger, and `mismatchedWallets` lists the first 50 by member id with `membershipId`, `walletBalance` and `ledgerBalance`. It reads every number in one read-only `REPEATABLE READ` transaction, so a wallet change that commits while it is read shows in all of them or in none. `make smoke` checks that the bank and the clearing accounts hold the wallets, the payables and the fee revenue, that its direct top-up waits in the direct top-up clearing, and that no wallet differs.
- `GET /ledger/merchants` answers the ledger of each merchant for the reconciliation of each merchant in payment-service: `feeRevenue`, the balance of the fee revenue, and for each merchant with an account or a payout in the ledger `merchantId`, `payables`, the balance of `MERCHANT_PAYABLES:<merchantId>`, `openPayouts`, the payouts recorded and not confirmed, and `confirmedPayouts`, the payouts recorded and confirmed, all in their own sign, `refunds`, the number of refund entries that took a share from its payables or its receivable, and `receivable`, the balance of `MERCHANT_RECEIVABLES:<merchantId>`, what the merchant owes for refunds after its payouts. `upTo` counts only the entries of the payments up to that payment id, read from the keys `payment-<id>-decrease`, `payout:<id>`, `confirmed:payout:<id>`, `opening:payment:<id>` and `refund:<id>:<refundId>`, and an entry whose key names no payment always counts. The merchants come by their number, `size` at a time, 200 when it is not sent and 1000 at most, after the number `after`, and `nextAfter` is the `after` of the next page or null on the last page. It reads every number in one read-only `REPEATABLE READ` transaction. A bad `size` or `after` answers 400 `INVALID_PAGE`, and a bad `upTo` answers 400 `INVALID_PAYMENT_ID`. Only payment-service calls it, see decision [0068](decisions/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md).
- At start and every `RECONCILE_EVERY`, 60 seconds, money-service reconciles the ledger the same way and keeps the answer for Prometheus. The gauges `jaypay_ledger_difference`, `jaypay_ledger_mismatched_wallets` and `jaypay_ledger_unbalanced_entries` carry the numbers of the last reconciliation that succeeded, `jaypay_ledger_clearing_oldest_item_age_seconds` the age of the oldest open item of each clearing account, labelled `account`, or 0 when none is open, and `jaypay_ledger_reconciled_timestamp_seconds` when it succeeded. None of them exists before the first reconciliation that succeeds, and a reconciliation that fails changes none of them. In `infra/docker/prometheus/alerts.yml`, `LedgerDoesNotReconcile` fires while the difference or the count of mismatched wallets is not 0, `LedgerEntryUnbalanced` while an entry does not balance, and `LedgerNotReconciled` once no money-service has reconciled the ledger for 5 minutes, or for 3 minutes no money-service reports a reconciliation at all. `BankTransferNotConfirmed` fires while the oldest item in `BANK_TRANSFER_CLEARING` is older than an hour, a payout or a bank transfer the bank has not confirmed. A balance in a clearing account, and any item in `DIRECT_TOP_UP_CLEARING`, raise no alert. Decision [0058](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0058-ledger-reconciled-on-a-schedule-for-its-alerts.md).
- At start and every `WATCH_EVERY`, 30 seconds, money-service reads what the automatic recovery gave up or cannot finish and keeps it for Prometheus: `jaypay_recharge_rollbacks_unconfirmed`, the top-ups stored as `ROLLBACK_UNCONFIRMED`, `jaypay_recharges_needing_review`, those of them the saga stopped asking the bank about, `jaypay_outbox_messages` and `jaypay_outbox_oldest_message_age_seconds`, the messages in `durably_outbox` and the time since the oldest was published, which a retry does not reset, `jaypay_deadlines_failed`, the deadlines that used all their attempts, and `jaypay_deadline_oldest_overdue_seconds`, the time since the oldest deadline that can still run was due. An age is 0 when nothing waits. None of them exists before the first read that succeeds, and a read that fails logs a `WARN` and changes none. In `alerts.yml`, `RechargeRollbackUnconfirmed` fires while a top-up is `ROLLBACK_UNCONFIRMED`, `OutboxMessageWaits` and `DeadlineOverdue` while the age is over 5 minutes, and `DeadlineFailed` while a deadline is failed. `FlowStepsDropped` fires for 10 minutes after a service dropped a flow step.
- `GET /money/top-ups/{membershipId}` returns the newest 50 top-ups of the member, newest first, each with `requestId`, `amount`, `status` (`PENDING`, `SUCCEEDED`, `FAILED` or `ROLLBACK_UNCONFIRMED`) and `requestedAt`. A top-up is an increase that is no refund and whose request id does not start with `remittance-`, the prefix of the credit of a remittance. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.
- `GET /money/reviews` lists the top-ups that need review, the ones stored as `ROLLBACK_UNCONFIRMED` with `review_needed_at` set, oldest first, each with `requestId`, `membershipId`, `amount`, `state`, `reviewNeededAt`, `ageSeconds`, `attempts`, the rollbacks sent so far, and `lastError`, what the bank last answered. `POST /money/reviews/{requestId}/ask-again` takes `reasonCode`, one of `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` and `OTHER`, `reason`, 1 to 1000 characters, and an optional `reference` of up to 200 characters, sends the rollback to banking-service once more and answers `{"requestId":…,"outcome":…}`: `REFUNDED` settles the top-up as failed and releases its amount from `RECHARGE_SUSPENSE`, and `UNCONFIRMED`, `REFUSED` and `NOT_ANSWERED` leave it in the list with that answer. `POST /money/reviews/{requestId}/resolve` takes `outcome`, `REFUNDED` or `CHARGED`, with the same three fields: `REFUNDED` does the same without asking the bank, and `CHARGED` releases the amount, records the entry of a top-up that succeeded, raises the balance, stores the wallet change as `1` and writes the top-up to `jaypay.wallet.recharged`. Both take the staff member from the `X-JayPay-Staff` header, which the gateway fills, and answer 403 `STAFF_NOT_NAMED` without it, 400 `REVIEW_REASON_REQUIRED` without a reason, 400 `REVIEW_REASON_CODE_UNKNOWN` without a known code, 400 `REVIEW_OUTCOME_UNKNOWN` for another outcome and 409 `NOT_IN_REVIEW` for a top-up that does not wait for review. Each action writes a row to `review_action` with the action, its outcome, the reason code, the reason, the reference and the staff member in the transaction of the change, so neither exists without the other, and a trigger refuses updates and deletes of the table. The admin console routes the list for every staff role and the actions for an operator or an admin. See decisions [0049](decisions/0049-an-operator-settles-a-recharge-that-needs-review-with-a-reason-and-an-audit-row.md) and [0052](decisions/0052-an-action-on-a-recharge-in-review-carries-a-reason-code-and-its-audit-row-is-kept.md).

### Endpoints

- `POST /money/increase` tops a wallet up synchronously.
- `POST /money/increase-eda` tops a wallet up through the saga and returns the wallet change.
- `POST /money/decrease` lowers a wallet synchronously.
- `POST /money/refund` gives a decrease back to its member.
- `POST /money/create-member-money` creates a wallet.
- `POST /money/member-money` returns the wallets of the given members.
- `GET /money/top-ups/{membershipId}` returns the newest top-ups of a member.
- `POST /ledger/payouts` records a payout in the ledger. Only payment-service calls it.
- `POST /ledger/payouts/confirm` moves a payout the bank confirmed to the bank. Only payment-service calls it.
- `POST /ledger/refunds` records the refund of a payment, from the merchant and the fee revenue to the wallet of the payer. Only payment-service calls it.
- `POST /ledger/transfers/confirm` moves a bank transfer the bank confirmed to the bank. Only remittance-service calls it.
- `GET /ledger/reconciliation` compares the accounts of the ledger with the wallets.
- `GET /ledger/merchants` answers the payables, the open payouts, the confirmed payouts and the receivable of each merchant and the fee revenue. Only payment-service calls it.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- `POST /money/increase` adds to a wallet without a bank withdrawal. The gateway routes it for no site, so only a caller inside the network reaches it, and a service checks no caller. The customer site tops up through `POST /money/increase-eda`, which answers 403 `NOT_YOUR_MEMBERSHIP` when the signed-in member names another member.
- A top-up that the Java version started through Axon Server is not finished by this version, which does not read the events of Axon Server. Its wallet change stays `0`.
- `GET /money/top-ups/{membershipId}` does not tell a direct top-up from a saga top-up, because a `wallet_change` row does not record which one it was. A top-up whose caller chose a request id that starts with `remittance-` is not listed.
- Wallets from before the `wallet` table stay in the old `member_money` table, which money-service no longer reads.
- The bank account of the ledger is what the ledger records, not a balance read from the bank, and nothing matches it with a bank statement. A remittance between two members takes the amount out of the bank account with its debit and brings it back with its credit, so the bank account is low by a remittance that is not finished.
- Nothing closes the items of the direct top-up clearing. They stay open until a bank transfer is matched with them, which nothing does yet.
- The ledger tells the credit of a remittance from a direct top-up only by its request id. An increase `remittance-<id>-increase` that a caller sends with the amount of a debit `remittance-<id>-decrease` it did not make, before remittance-service credits it, is booked against the bank, not the direct top-up clearing.
- The entries written before the clearing accounts keep their accounts. A direct top-up and the opening balances of `V2` stay in the bank, because a `wallet_change` row does not tell a direct top-up from a saga top-up, and a payout or a bank transfer recorded before them already credited the bank. A payout that a payment-service before 0.8.0 recorded without its settlement, then recorded again by 0.8.0, answers 409 `PAYOUT_RECORDED_OTHERWISE` and stays `PAID` for an operator.
- The ledger starts at the migration `V2`. The payments, fees and payouts before it are not in the ledger. A payment taken before it and not settled is refused as `PAYMENT_DEBIT_NOT_IN_LEDGER` since 0.15.0 and waits on the list of unpaid payments of payment-service, with no action that pays it out, because the data the Java version left are no longer considered, see decision [0063](decisions/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md). The fee of a payment taken before `V2` never enters the fee revenue.
- A wallet changed by a money-service of 0.7.0 on the new schema, during a rollout or a rollback, has no entry. The reconciliation shows it as a `difference` and a mismatched wallet, and nothing corrects the ledger. A payout settled by a payment-service of 0.7.0 is not in the ledger either, and leaves the payables and the bank too high by the same amount, which the `difference` does not show.
- `GET /ledger/reconciliation` is not routed through the admin gateway. It answers on the service port.
- Every money-service replica reconciles the whole ledger each minute, so the database reads it once a minute for each replica. A ledger that goes off shows in the gauges up to a minute and a scrape later, and the age of a clearing item is its age at the last reconciliation.
- The oldest item of the direct top-up clearing only grows older, because nothing closes those items, so its age says nothing that needs action.

## remittance-service

Sends money from one member's wallet to another member or to a bank account.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 3 MiB after the smoke test |
| Database | PostgreSQL `remittance`, table `remittance` |
| Calls | `membership-service`, `banking-service`, `money-service` |
| Called by | `gateway` |
| Kafka | Produces `jaypay.flow.events`, one record for each step of a remittance |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_BANKING_URL`, `SERVICE_MONEY_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

remittance-service calls `GET /memberships/{membershipId}` on membership-service to check the sender and the receiving member. It calls `POST /money/decrease`, `POST /money/increase` and `POST /money/refund` on money-service to take the amount from the sender, to give it to the receiving member, and to refund it, and `POST /ledger/transfers/confirm` once the bank confirmed a transfer. It calls `POST /banking/info` and `POST /banking/firmbanking/request` on banking-service to check the target account and to send the transfer. The code is in `backend/services/remittance-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the HTTP client, the database pool, the Kafka producer, the management port, the metrics and the logs come from `backend/libs/common`.

### What it does

`POST /remittance/request` takes a JSON body with `requestId`, `fromMembershipId`, `remittanceType` and `amount`. `remittanceType` `0` sends to the member `toMembershipId`, and `1` sends to the bank account `toBankName` and `toBankAccountNumber`.

- `amount` is a whole number of won from 1 to 10000000, the same limit as money-service. Any other amount answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.
- The sender must be a valid member, or the request answers 400 with `{"error":"INVALID_SENDER"}`. A receiving member must be a valid member other than the sender, or the request answers 400 with `{"error":"INVALID_RECEIVER"}`. A bank account needs a name and a number of 1 to 64 characters that banking-service accepts, or the request answers 400 with `{"error":"INVALID_BANK_ACCOUNT"}`. Another `remittanceType` answers 400 with `{"error":"INVALID_REMITTANCE_TYPE"}`.
- `requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id checks the sender and the receiver, then stores a `remittance` row with a new UUID as `remittanceId` and the status `REQUESTED` through `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and commits it before any money moves.
- A repeated request with the same id and the same sender, receiver and amount answers with the stored remittance, or carries an unfinished one on from where it stopped. A request that reuses an id for another remittance answers 409 with `{"error":"REQUEST_ID_REUSED"}`.
- When PostgreSQL does not answer, the request answers 500 with the default error body, and `/health` and `/health/ready` on the management port answer 503 `DOWN` until it answers again, so Kubernetes takes the pod out of its Service. `/health/live` stays `UP`.

Every move of money goes through money-service with a request id made from the remittance, so money-service applies it once however often it is repeated:

| Move | money-service call | Request id |
| --- | --- | --- |
| Take the amount from the sender, with `"bankTransfer":true` for a bank account | `POST /money/decrease` | `remittance-<remittanceId>-decrease` |
| Give it to the receiving member | `POST /money/increase` | `remittance-<remittanceId>-increase` |
| Give it back to the sender | `POST /money/refund` with `refundedRequestId` `remittance-<remittanceId>-decrease` | `remittance-<remittanceId>-refund` |

The statuses move only this way, and each move is one `UPDATE ... WHERE remittance_id = $1 AND remittance_status = $2`, so of two concurrent copies only one makes it:

| From | To | When |
| --- | --- | --- |
| `REQUESTED` | `DEBITED` | money-service took the amount from the sender |
| `REQUESTED` | `FAILED` | the sender's balance is lower than the amount. No money moved. |
| `DEBITED` | `COMPLETED` | money-service gave the amount to the receiving member |
| `DEBITED` | `REFUNDING` | money-service refused to give the amount to the receiving member |
| `DEBITED` | `TRANSFERRING` | a bank remittance is about to send the firm banking transfer |
| `TRANSFERRING` | `COMPLETED` | the bank reported the transfer as done and money-service confirmed it in the ledger |
| `TRANSFERRING` | `REFUNDING` | the bank reported the transfer as failed |
| `REFUNDING` | `REFUNDED` | money-service gave the amount back to the sender |

`COMPLETED`, `FAILED` and `REFUNDED` are final and answer 200 with the remittance. When money-service gives no answer, the request answers 503 with `{"error":"REMITTANCE_NOT_CONFIRMED"}` and the remittance stays `REQUESTED`, `DEBITED` or `REFUNDING` until the same request is sent again or the sweep carries it on. Sending the same request again repeats the unanswered call with the same request id and finishes the remittance, so a remittance whose credit failed ends `REFUNDED` with the sender's balance as before. The members are checked only on the first request, and money-service refunds whatever the state of the sender, so a remittance that took the sender's money ends `COMPLETED` or `REFUNDED` even after the sender or the receiver stopped being valid, see [0029](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0029-refund-passes-whatever-the-member-state.md).

A bank remittance sends its transfer with the request id `remittance-<remittanceId>-transfer`, after the sender was debited, so the company account never pays out money the sender still holds. banking-service sends a transfer once per request id. When the bank gives no answer, or the service stops between the status change and the call, the remittance stays `TRANSFERRING` and the request answers 503 with `REMITTANCE_NOT_CONFIRMED`. Sending the same request again asks banking-service again under the same id, so the transfer lands once, and a refused transfer ends `REFUNDED`. Once the bank reported the transfer as done, remittance-service sends `POST /ledger/transfers/confirm` with the request id of the debit, and the remittance stays `TRANSFERRING` until money-service answers it, so a repeat or the sweep confirms it once without sending the transfer again. banking-service answering 400 counts as a refused transfer. Any other answer without a transfer status leaves the remittance `TRANSFERRING`.

At start and every 30 seconds, remittance-service sweeps the remittances that are still `REQUESTED`, `DEBITED`, `TRANSFERRING` or `REFUNDING` 60 seconds after their request, and carries each on through the same code as a repeated request, with the same request ids. A remittance is swept again each further 60 seconds after its request, up to five sweeps. The sweep counts each one in `sweep_attempts` in the same `UPDATE ... FOR UPDATE SKIP LOCKED` that picks the remittance, so instances that sweep at once do not pick it twice in one wait, and a sweep and a repeated request at once send the same request ids, which money-service and banking-service apply once. A remittance the sweep finishes is logged at `INFO`. When the last sweep still gets no confirmation, remittance-service logs an error with the remittance id and the status it stays in, and the remittance keeps that status with `sweep_attempts` at the limit. The status names the call that was not confirmed: `REQUESTED` the debit, `DEBITED` the credit, `TRANSFERRING` the transfer and `REFUNDING` the refund, each under `remittance-<remittanceId>-<move>`. The same request sent again still finishes it. The gauge `jaypay_remittance_sweeps_given_up` counts the unfinished remittances that the sweep tried 5 times and no longer tries. remittance-service sets it after every sweep, and `RemittanceSweepGaveUp` in `infra/docker/prometheus/alerts.yml` fires while it is not 0.

- `GET /remittance/{membershipId}` returns the newest 50 remittances of the member, newest first by the time of the request: every one the member sent, and the ones the member received that are `COMPLETED`, because the others never reached the receiver's wallet. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.

Every answer with a remittance carries `remittanceId`, `requestId`, `fromMembershipId`, `remittanceType`, `toMembershipId`, `toBankName`, `toBankAccountNumber`, `amount`, `remittanceStatus` and `requestedAt`, in that order. `make smoke` sends money between two members, repeats the remittance, reuses its id for another amount, sends more than the balance, a bad amount and a remittance to the sender, sends money to a bank account and repeats it, and checks that the two wallets always hold the same total.

The tests in `backend/services/remittance-service/tests` run against PostgreSQL in a container started by Testcontainers. `java_schema.rs` starts the Java image of 0.9.0 on the same database to show that each version runs on the schema the other left, and that both answer the same history and the same refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

### Logs, traces and metrics

The service logs, traces and serves `http_server_requests_seconds` and `http_client_requests_seconds` the way money-aggregation-service does. It also serves `db_pool_connections_active`, `db_pool_connections_idle`, `db_pool_connections_pending` and `db_pool_connections_max` for its pool, so the pool panels of the dashboard Service overview show it. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

### Endpoints

- `POST /remittance/request` sends money to a member or to a bank account. It reads a JSON body and answers 415 to a form.
- `GET /remittance/{membershipId}` returns the newest remittances a member sent or received.
- `GET /remittance/reviews` lists the remittances the sweep gave up on, the unfinished ones that used all their sweeps, oldest first, each with `remittanceId`, `requestId`, `fromMembershipId`, `amount`, `state`, `requestedAt`, `ageSeconds`, `attempts` and `lastError`, which says which call was not confirmed.
- `POST /remittance/reviews/{remittanceId}/retry` carries the remittance on once more through the code of the sweep and answers the remittance as it is afterwards. It changes no direction: a remittance that still gets no answer stays in the list.
- `POST /remittance/reviews/{remittanceId}/refund` turns the remittance to `REFUNDING` and refunds the sender through money-service with the request id `remittance-<remittanceId>-refund`, so a repeat refunds once. A remittance that is still `REQUESTED` answers 409 with `{"error":"DEBIT_NOT_CONFIRMED"}`, because nobody knows whether the sender was debited.
- Both actions read a JSON body with `reasonCode`, one of `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` and `OTHER`, `reason`, 1 to 1000 characters, and an optional `reference` of up to 200 characters, such as the number of a support case or of a bank statement line. Without a reason they answer 400 with `{"error":"REVIEW_REASON_REQUIRED"}`, with another code 400 with `{"error":"REVIEW_REASON_CODE_UNKNOWN"}`, without the `X-JayPay-Staff` header the gateway fills 403 with `{"error":"STAFF_NOT_NAMED"}`, and for a remittance that is not in the list 409 with `{"error":"NOT_IN_REVIEW"}`. Each action writes a row to `review_action` with the action, the status before it, the reason code, the reason, the reference and the staff member, in the transaction that changes the remittance, so an action that cannot be recorded does not happen. A trigger refuses every update and delete of that table.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- The sender comes from the request body, not from a token, so a caller can send money from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- A remittance that money-service or banking-service did not confirm within its sweeps waits for an operator or a repeated request. The admin console does not show it. An operator finds it in the error log, or in the `remittance` table by a status other than `COMPLETED`, `FAILED` or `REFUNDED` and `sweep_attempts` at five. A remittance that a version before the sweep left unfinished has waited longer than every sweep, so its sweeps come one per 30 seconds, all five within about two minutes of the start.
- A refund that money-service refuses with `NOT_REFUNDABLE` is swept like an unanswered one and ends at the error log.
- remittance-service trusts any caller and calls money-service and banking-service without service-to-service authentication ([#100](https://github.com/chrysaor/JayPay/issues/100)).
- The limit of an amount and the timing of the sweep are constants in `backend/services/remittance-service/src/lib.rs`, so changing them takes a new image. The Java version read them from `REMITTANCE_AMOUNT_MAX` and `remittance.sweep.*`.
- Remittances from before the `remittance` table stay in the old `request_remittance` table, which remittance-service no longer reads.

## payment-service

Takes payments from member wallets to merchants and pays each merchant its payouts every 30 seconds.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 3 MiB after the smoke test |
| Database | PostgreSQL `payment`, tables `payment`, `merchant`, `payout`, `payout_payment`, `payout_stop`, `merchant_api_key`, `checkout_session`, `review_action`, `merchant_reconciliation_mismatch`, `merchant_reconciliation_run`, `refund`, `merchant_refund_control`, `merchant_refund_control_change`, `refund_approval`, `durably_outbox`, `webhook_endpoint`, `webhook_endpoint_change`, `webhook_event`, `webhook_delivery` and `webhook_delivery_action` |
| Calls | `banking-service`, `membership-service`, `money-service` |
| Called by | `gateway` |
| Kafka | Produces `jaypay.flow.events`, one record for each step of a payment, of its settlement and of a refund |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS`, `PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS`, `PAYMENT_REFUND_LIMIT_PER_PAYMENT`, `PAYMENT_REFUND_WINDOW_DAYS`, `PAYMENT_WEBHOOK_ENCRYPTION_KEY`, `PAYMENT_WEBHOOK_PRIVATE_ADDRESSES_ALLOWED`, `SERVICE_BANKING_URL`, `SERVICE_MEMBERSHIP_URL`, `SERVICE_MONEY_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secrets are `DATABASE_PASSWORD` and `PAYMENT_WEBHOOK_ENCRYPTION_KEY`. |

payment-service calls `GET /memberships/{membershipId}` on membership-service to check the paying member and the merchant. It calls `POST /money/decrease` on money-service to take the price from the paying member's wallet, naming the merchant and the fee for the ledger, `POST /ledger/payouts` to record the payout of a payment before it sends it, `POST /ledger/payouts/confirm` once the bank confirmed it, `POST /ledger/refunds` for each refund, `GET /ledger/reconciliation` before a settlement run pays anything, and `GET /ledger/merchants` for the reconciliation of each merchant. It calls `GET /banking/account/{membershipId}` on banking-service for the merchant's account and `POST /banking/firmbanking/request` for the transfer of a payout. The code is in `backend/services/payment-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the HTTP client, the database pool, the Kafka producer, the management port, the metrics and the logs come from `backend/libs/common`.

### What it does

`POST /payment/request` takes a JSON body with `requestId`, `requestMembershipId`, `franchiseId` and `requestPrice`.

- `requestPrice` is a whole number of won from 1 to 10000000, the same limit as money-service. Any other price answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.
- The paying member must be a valid member, or the request answers 400 with `{"error":"INVALID_PAYER"}`. The merchant, `franchiseId`, must be a valid corporate member, or the request answers 400 with `{"error":"INVALID_MERCHANT"}`, and must not be switched off, or the request answers 400 with `{"error":"MERCHANT_SUSPENDED"}`. payment-service checks all three only on the first request with an id, the way remittance-service checks the sender and the receiver.
- The server sets the fee from the merchant's record in the `merchant` table, which holds the merchant's member id, its fee rate in basis points and its status, `ACTIVE` or `SUSPENDED`. The first payment to a corporate member that has no record stores one through `INSERT ... ON CONFLICT (merchant_id) DO NOTHING`, at 300 basis points, 3%, and `ACTIVE`. The rate of the merchant is stored on the payment, so a later change of the rate leaves the payments taken before it as they are. A fee rate in the body is ignored. Decision [0051](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0051-merchant-model-in-payment-service.md).
- The fee is `floor(requestPrice * basis points / 10000)` won, so any fraction of a won goes to the merchant. The payout is `requestPrice - fee`. Both are stored on the payment when it is taken, and a check constraint keeps `fee + payout = request_price`. The unit tests of `src/domain.rs` pin the rounding at the edges: 33 won at 3% has the fee 0, 34 won has the fee 1, and 10000000 won has the fee 300000.
- `requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id stores a `payment` row with the status `REQUESTED` through `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and commits it before anything else. Then payment-service calls `POST /money/decrease` with the request id `payment-<paymentId>-decrease`, so money-service takes the price once however often the call is repeated.
- A debit that succeeds moves the payment to `PAID`, and a balance lower than the price moves it to `FAILED`. Both answer 200 with the payment. Each move is one `UPDATE ... WHERE payment_status = 'REQUESTED'`.
- A repeated request with the same id and the same payer, merchant and price answers with the stored payment. A payment that is still `REQUESTED` calls money-service again with the same debit id, even when the payer or the merchant changed since the first request, so a payment whose debit landed ends `PAID` and one whose debit was refused ends `FAILED`. A request that reuses an id for another payment answers 409 with `{"error":"REQUEST_ID_REUSED"}`.
- When money-service gives no answer, the request answers 503 with `{"error":"PAYMENT_NOT_CONFIRMED"}` and the payment stays `REQUESTED` until the same request is sent again or the sweep finishes it.
- When PostgreSQL does not answer, the request answers 500 with the default error body, and `/health` and `/health/ready` on the management port answer 503 `DOWN` until it answers again, so Kubernetes takes the pod out of its Service. `/health/live` stays `UP`.
- At start and every 30 seconds, payment-service sweeps the payments that are still `REQUESTED` 60 seconds after their request, and calls money-service again with the same debit id, the way a repeated request does. A payment is swept again each further 60 seconds, up to five sweeps. A run of the sweep takes one payment at a time: one `UPDATE ... FOR UPDATE SKIP LOCKED` picks it and counts the sweep in `sweep_attempts`, and the run calls money-service for it and stores the outcome before it picks the next, which is never one it picked before. So instances that sweep at once do not pick a payment twice in one wait, the count is committed before the debit call of that sweep goes out, and a run that stops costs no payment it did not pick a sweep. When the store fails after money-service answered for a payment, the run logs an error with the payment id and the debit id, a second one when that was the last sweep of the payment, and goes on with the others. A payment whose debit landed ends `PAID`, one whose debit was refused ends `FAILED`, and the sweep logs each at `INFO`. When money-service still gives no answer at the last sweep, payment-service logs an error with the payment id and the debit id, and the payment stays `REQUESTED` with `sweep_attempts` at the limit. The same request sent again still finishes it.

The statuses move only this way: `REQUESTED` to `PAID` or `FAILED`, and `PAID` to `SETTLED`.

- `GET /payment/normal-status` returns the `PAID` payments that wait for settlement, without those of a merchant whose record is not `ACTIVE`, the same list the settlement reads, so no payout goes to a switched-off merchant. A payment whose merchant has no record is listed. Switched on again, the merchant's payments are listed again.
- `GET /merchants/{merchantId}` returns `merchantId`, `feeRateBasisPoints` and `merchantStatus` of a merchant, or 404 `MERCHANT_NOT_FOUND` when the member has no record yet.
- `PUT /merchants/{merchantId}` takes `{"feeRateBasisPoints":<0 to 10000>,"merchantStatus":"ACTIVE"|"SUSPENDED"}`, stores both, creating the record when there is none, and answers with the record. Another fee rate answers 400 `INVALID_FEE_RATE`, another status 400 `INVALID_MERCHANT_STATUS`, and a member that is not a corporate member, valid or not, 404 `MERCHANT_NOT_FOUND`. It asks membership-service, and answers 503 `MEMBERSHIP_NOT_CONFIRMED` when that gets no answer. The admin console calls it for an operator or an admin.
- `GET /payment/history/{membershipId}` returns the newest 50 payments the member made, newest first by the time of the request. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.
- `POST /payment/finish-settlement` takes `{"paymentId":"<id>"}`. For a `PAID` payment it first records the payout with `POST /ledger/payouts` on money-service, with the payment id, the request id of its debit, the merchant, the `payout` and the `fee`, and confirms it with `POST /ledger/payouts/confirm`. When money-service does not confirm either, the call answers 503 with `{"error":"PAYOUT_NOT_RECORDED"}` and the payment stays `PAID`, so the next settlement run sends the payout under the same request id, which banking-service answers as a repeat, and records it again, which money-service records once. Then it runs one `UPDATE ... SET payment_status = 'SETTLED' WHERE payment_id = $1 AND payment_status = 'PAID'`. The call that changes the row answers `{"paymentId":<id>,"paymentStatus":"SETTLED","alreadySettled":false}`. A payment that is already settled answers the same with `"alreadySettled":true` and changes nothing. A `REQUESTED` or `FAILED` payment answers 409 with `{"error":"PAYMENT_NOT_PAID"}`, and an unknown id answers 404 with `{"error":"PAYMENT_NOT_FOUND"}`. The settlement of payment-service does the same steps in process and does not call it. It stays for a settlement-service of 0.7.0 that runs during a rollout or a rollback. The admin console has no button for it, and auth-service refuses it to every staff role.

Every answer with a payment carries `paymentId`, `requestId`, `requestMembershipId`, `franchiseId`, `requestPrice`, `feeRateBasisPoints`, `fee`, `payout`, `paymentStatus`, `requestedAt` and `approvedAt`, in that order. `make smoke` pays a merchant, repeats the payment, pays above the balance, checks that no staff role may settle a payment by hand, checks that the settlement job settles the payment once the bank holds its payout, and checks that a merchant an operator switched off keeps its paid payment out of the settlement list and is refused a new payment, and is paid at the fee rate the operator set once it is switched on again.

### API keys and checkout sessions

A merchant asks for the payment of one order from its own server, sends the member to JayPay to approve it, and reads the result from its server afterwards. Decision [0044](decisions/0044-a-merchant-takes-a-payment-through-a-checkout-session.md). The gateway routes none of these endpoints yet, and no screen calls them.

- `POST /merchants/{merchantId}/api-keys` creates a key for a corporate member and answers `keyId`, `key`, `prefix` and `createdAt`. The key is `jp_` and 64 hex digits, from 32 bytes of the operating system's random source, and this answer is the only place it is ever shown. The table `merchant_api_key` stores its SHA-256 hash, its first 11 characters as `prefix`, and the times it was created and revoked. A merchant holds any number of keys. A member that is not a corporate member answers 404 `MERCHANT_NOT_FOUND`, as `PUT /merchants/{merchantId}` does.
- `GET /merchants/{merchantId}/api-keys` lists `keyId`, `prefix`, `scopes`, `createdAt` and `revokedAt` of each key, oldest first, and never the key or its hash.
- A key carries `scopes`, one or more of `CHECKOUT`, which opens and reads checkout sessions, `READ`, which reads the merchant, its payments, payouts, reconciliation and refunds, and `REFUND`, which asks for a refund, and `WEBHOOK`, which manages the webhook endpoints and the deliveries of the merchant. `POST /merchants/{merchantId}/api-keys` takes an optional body `{"scopes": [...]}`, and without a body the key gets `CHECKOUT`, `READ` and `REFUND`, not `WEBHOOK`. An empty list, an unknown scope or a list that is not one answers 400 `INVALID_SCOPES`. A key without the scope of a request answers 403 `API_KEY_SCOPE_MISSING`. The migration `0015` gives every key issued before it all three, so a key keeps doing what it did, see decision [0073](decisions/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md). The migration `0017` lets `scopes` name `WEBHOOK` and gives it to no key, see decision [0074](decisions/0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md).
- `DELETE /merchants/{merchantId}/api-keys/{keyId}` revokes a key and answers it with `revokedAt`. Sent again, it answers the same time. A key of another merchant or an unknown `keyId` answers 404 `API_KEY_NOT_FOUND`. The next request with a revoked key is refused, because each request reads the key.
- The three answer 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member than the one signed in, and a request without the mark of the site passes, the rule of `GET /payment/history/{membershipId}`.
- `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` take the key as `Authorization: Bearer <key>`, which needs the scope `CHECKOUT`. A request without one, with one that is malformed, unknown or revoked, or with more than one `Authorization` header answers 401 `INVALID_API_KEY`, the same for each. The key and its hash are in no log line, span or error body: the log names a key by its `keyId`.
- `POST /checkout/sessions` takes `orderId`, 1 to 64 letters, digits, `-` or `_`, `amount`, a whole number of won from 1 to 10000000 as in `POST /payment/request`, `orderName`, 1 to 100 characters, and `returnUrl`, and stores a row of `checkout_session` that expires 15 minutes later. Its `sessionId` is `cs_` and 32 hex digits from 16 random bytes. `returnUrl` is at most 2048 printable ASCII characters and starts with `https://` and a host, or with `http://localhost` or `http://127.0.0.1`, each with or without a port, for development. Anything else, and a URL with a user name before the host or a backslash, answers 400 `INVALID_RETURN_URL`. The other fields answer 400 `INVALID_ORDER_ID`, `INVALID_AMOUNT` and `INVALID_ORDER_NAME`.
- A merchant has one session for an `orderId`, through `INSERT ... ON CONFLICT (merchant_id, order_id) DO NOTHING`. The same `orderId` with the same amount answers the first session as it is now, whatever its status and whatever the other fields say, and with another amount 409 `ORDER_ID_REUSED`. Two merchants may use the same `orderId`.
- A merchant that is switched off answers 400 `MERCHANT_SUSPENDED` and gets no session, as it gets no payment. The first session of a corporate member without a record stores the record, as its first payment does.
- `GET /checkout/sessions/{sessionId}` answers the session of the merchant the key belongs to. A session of another merchant, an unknown id and a malformed id answer the same 404 `SESSION_NOT_FOUND`.
- `GET /payment/checkout/{sessionId}` answers the same fields to whoever holds the id, for the checkout screen. It takes no key.
- `POST /payment/checkout/{sessionId}/approve` takes `{"membershipId":"<the paying member>"}` and answers 403 `NOT_YOUR_MEMBERSHIP` the way `POST /payment/request` does. It then is that request: the payment has the `sessionId` as its `requestId`, the merchant and the amount of the session and the paying member, so the checks, the fee, the debit, the 503 `PAYMENT_NOT_CONFIRMED` and the sweep are those above, and a second approval by the same member answers the stored payment and takes nothing. A member who approves a session another member approved, or one whose id a payment of something else took, answers 409 `SESSION_ALREADY_APPROVED`. A session that expired before any approval answers 409 `SESSION_EXPIRED` and stores no payment.
- A session stores no status. Each read takes it from the payment under its id: no payment is `OPEN`, or `EXPIRED` once the 15 minutes are over, a `REQUESTED` payment is `OPEN` even after them, `PAID` and `SETTLED` are `PAID`, and `FAILED` is `FAILED`. So the status of a session and its payment cannot differ, and a payment the sweep finishes shows on the session at the next read. A payment under the id that went to another merchant or took another amount, which `POST /payment/request` accepts from a member who knows the id, reads `FAILED` without a `paymentId` and never `PAID`.
- A `FAILED` session stays failed, as a failed `requestId` does: a balance below the amount ends it, and the merchant opens a session under another `orderId` for the next attempt.

Every answer with a session carries `sessionId`, `merchantId`, `orderId`, `orderName`, `amount`, `returnUrl`, `status`, `paymentId`, which is null until a payment of the session exists, `createdAt` and `expiresAt`, in that order.

### What a merchant reads

A merchant checks its own sales and payouts: the payments it received, the sum of a period, its payouts, why a paid payment is not paid out yet, and whether it is switched off. Decision [0064](decisions/0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md).

- Who reads. `GET /merchants/{merchantId}/payments`, `.../payments/summary`, `.../payouts` and `GET /merchants/{merchantId}` read the request in this order. A request of the customer site, with `X-JayPay-Customer-Site`, reads only the merchant whose member number is `X-JayPay-Member-Id`, and any other answers 403 `NOT_YOUR_MEMBERSHIP`. A request of the admin console, with `X-JayPay-Staff`, reads any merchant, and its `Authorization` header, which holds the staff token, is not read as an API key. Any other request with an `Authorization` header must carry an API key that is not revoked, and answers 401 `INVALID_API_KEY` otherwise, as the checkout sessions do, and 403 `NOT_YOUR_MERCHANT` with the key of another merchant. A request with none of the three reads any merchant, as the other endpoints of the service trust the network. A `merchantId` that is not a member number answers 400 `INVALID_MERCHANT_ID`.
- The gateway routes the four reads on the customer site for the signed-in member and the three lists on the admin console for every staff role. It routes no endpoint that takes an API key yet.
- `GET /merchants/{merchantId}/payments` lists the payments of the merchant newest first by `paymentId`, each with `paymentId`, `requestId`, `orderId`, `amount`, `feeRateBasisPoints`, `fee`, `payout`, `paymentStatus`, `unpaidReason`, `requestedAt`, `approvedAt`, `refundedAmount`, what its refunds took, refused ones left out, and `refundableAmount`, what is left of a `PAID` payment whose payout has not started and 0 otherwise. `orderId` is the order of the checkout session the payment took, a session of the same merchant and amount whose `sessionId` is the `requestId`, and null for a payment of `POST /payment/request`. `unpaidReason` is the reason of `GET /settlement/unpaid-payments` for a `PAID` payment and null for any other status, so `PAID` and `SETTLED` tell paid from paid out. It filters by `status`, one of the four or 400 `PAYMENT_STATUS_UNKNOWN`, by `orderId`, or 400 `INVALID_ORDER_ID`, and by `from` and `to`.
- `GET /merchants/{merchantId}/payments/summary` sums the `PAID` and `SETTLED` payments of a period: `count`, `sales`, the sum of the amounts, `fees`, `paidOut`, the payouts of the `SETTLED` ones, and `notPaidOut`, the payouts of the `PAID` ones, and `refunds`, the amounts refunded, with `merchantId`, `from` and `to`. `fees`, `paidOut` and `notPaidOut` are what is left after the refunds. Each payment stores its fee and its payout and the two add up to its amount, so `sales - refunds` is `paidOut + fees + notPaidOut`, and the sums are those of the same period of the list. A merchant without payments answers zeros.
- `GET /merchants/{merchantId}/payouts` lists the payout attempts of the merchant newest first by `payoutId`, each with `payoutId`, `requestId`, `amount`, `bankName`, `bankAccountNumber`, `payoutStatus`, `notPaidReason`, `PAYOUT_UNCONFIRMED` or `PAYOUT_REFUSED` and null once paid, `refusalCode`, which is null until banking-service names why the bank refused, `requestedAt`, `answeredAt` and `payments`, the `paymentId` and `attempt` of each payment the payout covers. It filters by `from` and `to`.
- A list takes `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, and answers `nextBefore`, null on the last page, so a row that arrives while the merchant pages does not move the rows of the pages after it. Another `size` or `before`, or one sent twice, answers 400 `INVALID_PAGE`. `from` and `to` are RFC 3339 instants compared with `requestedAt`, `from` included and `to` not, and either may be left out. A period that ends before it starts or a time that does not parse answers 400 `INVALID_PERIOD`.
- `GET /merchants/{merchantId}` answers `merchantStatus`, `SUSPENDED` while the merchant is switched off.
- The migration `0006` adds the indexes `payment_of_merchant` on `(franchise_id, payment_id)` and `payout_of_merchant` on `(merchant_id, payout_id)`, which the lists and the summary read.

### Refunds

A merchant or staff give a customer back all or part of a `PAID` payment whose payout has not started. Decision [0070](decisions/0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md).

- `POST /payments/{paymentId}/refunds` takes `amount`, a whole number of won from 1, all that is left when it is not sent, `reason`, `REQUESTED_BY_CUSTOMER`, `DUPLICATE`, `FRAUDULENT` or `MERCHANT_REQUEST`, `memo`, up to 500 characters, and `expectedRefundableAmount`, and requires the header `Idempotency-Key`, 1 to 255 characters. The merchant of the payment sends it with its API key, and the refund keeps the prefix of the key as `requester`. Staff send it with `X-JayPay-Staff` and a memo, and the refund keeps the name. A payment of another merchant answers 404 `PAYMENT_NOT_FOUND`, as an unknown one does, and a request without a key or staff answers 401 `INVALID_API_KEY`.
- A bad field answers 400 and writes nothing: `IDEMPOTENCY_KEY_REQUIRED`, `INVALID_AMOUNT`, `INVALID_EXPECTED_REFUNDABLE_AMOUNT`, `REFUND_REASON_UNKNOWN`, `INVALID_MEMO`, and `REFUND_MEMO_REQUIRED` for staff.
- The request locks the payment row and decides in that transaction. A refund it takes answers 201 with the refund. A refund it refuses is stored as `REFUSED` and answers 409 with the reason as `error` and the refund: `PAYMENT_NOT_PAID`, `REFUND_WINDOW_EXPIRED` for a merchant after `PAYMENT_REFUND_WINDOW_DAYS` from the payment, 180 in every environment, `REFUND_LIMIT_REACHED` after `PAYMENT_REFUND_LIMIT_PER_PAYMENT` refunds taken, 20 in every environment, `REFUND_OVER_THE_PAYMENT`, and `REFUNDABLE_AMOUNT_CHANGED` when `expectedRefundableAmount` is not what is left. Staff are held to neither when they send a `reference`, see Refund controls and approval below, and a merchant whose refunds staff switched off gets `REFUNDS_DISABLED`. `PAYOUT_STARTED` is no longer given since 0.15.0 and stays only on the refunds refused before.
- The same `Idempotency-Key` of the merchant with the same body answers the same refund as it is now, and with another body 409 `IDEMPOTENCY_KEY_REUSED`. `UNIQUE (merchant_id, idempotency_key)` keeps one refund for a key.
- The fee comes back in proportion: after each refund the fee given back is `floor(refunded * fee / price)`, kept between what the payout left can carry and the fee left, and the refund that leaves nothing gives back all the fee left. The share of the merchant is the amount less the fee given back. The refund stores both, and the payment adds them to `refunded_amount`, `refunded_fee` and `refund_count`, which a check constraint keeps within the price and the fee.
- A taken refund is `REQUESTED` and calls `POST /ledger/refunds`. The answer makes it `SUCCEEDED` with `ledger_entry_key`, `REFUSED` with the refusal of the ledger, which gives the amount back to what is refundable, or `NO_WALLET_TO_RECEIVE`. No answer leaves it `REQUESTED`, and the sweep every 30 seconds asks again with the same entry key, without end.
- `GET /payments/{paymentId}/refunds` lists the refunds of a payment and `GET /merchants/{merchantId}/refunds` those of a merchant, newest first, with `size` and `before` as the payments of a merchant. Each refund carries `refundId`, `paymentId`, `merchantId`, `payerId`, `amount`, `feeBack`, `merchantShare`, `reason`, `memo`, `requesterKind`, `MERCHANT_KEY` or `STAFF`, `requester`, `refundStatus`, `refusalReason`, `ledgerEntryKey`, `requestedAt`, `concludedAt` and `afterPayout`, true when the payout of the payment had started.
- `GET /settlement/refunds?status=` lists the refunds of one status for staff, oldest first, 200 at most, and a missing or unknown status answers 400 `REFUND_STATUS_UNKNOWN`. `POST /settlement/refunds/{refundId}/ask-again` asks the ledger again about a `REQUESTED` or `NO_WALLET_TO_RECEIVE` refund, and `.../close` makes a `NO_WALLET_TO_RECEIVE` refund `REFUSED` with `CLOSED_BY_STAFF`. Both take a reason as the ask about a payout does and write a row of `review_action` with `refund_id`, and another state answers 409 `REFUND_NOT_WAITING`.
- A settlement run starts the payout of a payment under the same lock, by setting `payout_started_at`, only when no refund of it is `REQUESTED`, `AWAITING_APPROVAL` or `NO_WALLET_TO_RECEIVE`. Such a payment waits with the reason `REFUND_IN_PROGRESS`, and `POST /payment/finish-settlement` answers it 409 `REFUND_IN_PROGRESS`. A payment refunded in part pays out its payout less the shares refunded, and a payment refunded down to the fee it keeps owes the merchant nothing and stays `PAID` without a payout.
- A refund of a payment whose payout started, or that is `SETTLED`, is taken as one after the payout, `refund.after_payout`, and the share of the merchant becomes what it owes, its receivable, see decision [0072](decisions/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md). The run stores what the payout owes in `payment.payout_owed` and keeps back what the merchant owes in `payment.payout_offset`, up to that payout, so the amount sent is `payout_owed - payout_offset`, and a refund while the transfer waits for the bank changes neither. A run that sends 0 confirms and settles the payment without a transfer. While a refund after the payout of a merchant is `REQUESTED`, `AWAITING_APPROVAL` or `NO_WALLET_TO_RECEIVE`, no payout of that merchant starts and each waits with `REFUND_IN_PROGRESS`. Under the lock `merchant-payouts:<merchantId>`, a payout does not start while the merchant owes more than all its unstarted payouts are worth: its payments wait with `MERCHANT_BALANCE_NEGATIVE`, `merchant.negative_balance_since` keeps when that began, and its payouts go on once new sales cover what it owes.
- `GET /settlement/negative-balances` lists those merchants, oldest first, each with `merchantId`, `balance`, `owed` less `receivable`, `owed`, the payouts not started, `receivable`, `negativeSince` and `overdue`, true once it has lasted longer than `PAYMENT_NEGATIVE_BALANCE_OVERDUE_AFTER_SECONDS`, 60 to 31536000 and 604800 in every environment. After every run payment-service serves `jaypay_merchant_balances_negative` and `jaypay_merchant_balances_negative_overdue`, how many merchants are listed and how many are overdue, and logs an error for each overdue merchant. `MerchantBalanceNegativeTooLong` in `infra/docker/prometheus/alerts.yml` fires while the second is not 0. The admin console routes it for every staff role.
- The migration `0014` adds `payout_owed` and `payout_offset` to `payment`, `after_payout` to `refund` and `negative_balance_since` to `merchant`, and money-service `after_payout` to `payment_refund`. The release before runs on it, because it reads none of them and every new column may be null or has a default.
- After every sweep payment-service serves `jaypay_refunds_requested`, `jaypay_refunds_no_wallet_to_receive` and `jaypay_refunds_awaiting_approval`, how many wait, and `jaypay_refunds_requested_oldest_age_seconds`, `jaypay_refunds_no_wallet_to_receive_oldest_age_seconds` and `jaypay_refunds_awaiting_approval_oldest_age_seconds`, how long the oldest has waited. `RefundNotRecorded` fires once a refund has waited 15 minutes for the ledger, `RefundHasNoWalletToReceiveIt` while one waits for a wallet, and `RefundAwaitingApprovalTooLong` once one has waited an hour for an operator.

### Refund controls and approval

Staff control the refunds of each merchant, and a refund over the limit of a day of its merchant waits for an operator who did not ask for it. Decision [0073](decisions/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md).

- `GET /merchants/{merchantId}/refund-controls` answers `refundsEnabled`, `dailyAmountLimit` and `dailyCountLimit` to staff and to the merchant itself, as `GET /merchants/{merchantId}` does. A merchant without a row of `merchant_refund_control` answers `true`, `null` and `null`, refunds on and no limit.
- `PUT /merchants/{merchantId}/refund-controls` takes `refundsEnabled`, `dailyAmountLimit`, null or a whole number of won from 0 to 1000000000000, `dailyCountLimit`, null or a whole number from 0 to 100000, and a reason as the ask about a payout does, `reasonCode`, `reason` and `reference`. Only staff send it, and a request without `X-JayPay-Staff` answers 403 `STAFF_NOT_NAMED`. A bad value answers 400 `INVALID_REFUND_CONTROLS`. In one transaction it changes `merchant_refund_control` and writes a row of `merchant_refund_control_change` with the values before and after, `changed_by` `STAFF`, `staff`, `reason_code`, `reason` and `reference`, which a trigger keeps from being changed or deleted.
- `GET /merchants/{merchantId}/refund-controls/changes` lists those rows for staff, newest first, with `size` and `before` as the payments of a merchant, and answers 403 `STAFF_NOT_NAMED` to anyone else.
- A merchant whose refunds are off has each refund of its API key refused as `REFUNDS_DISABLED`. Staff still refund.
- Under the lock `merchant-refund-limit:<merchantId>`, taken only while a limit is set, the request sums the refunds of the merchant that are `REQUESTED`, `SUCCEEDED` or `NO_WALLET_TO_RECEIVE` and were asked in the last 24 hours, by the key or by staff. A refund that would pass `dailyCountLimit` or `dailyAmountLimit` is taken as `AWAITING_APPROVAL` with `approvalReason` `DAILY_COUNT_LIMIT` or `DAILY_AMOUNT_LIMIT`, holds what is refundable and the payouts as a `REQUESTED` one does, and is not sent to the ledger. Refunds sent at once never pass a limit, because the lock orders them.
- `POST /settlement/refunds/{refundId}/approve` makes an `AWAITING_APPROVAL` refund `REQUESTED` and sends it to the ledger, and `.../refuse` makes it `REFUSED` with `REFUSED_BY_APPROVER` and gives the amount back to what is refundable. Each takes a reason as the ask about a payout does and, in the transaction of the change, writes a row of `refund_approval` with the refund, the payment, the merchant, the amount, the requester, the decision and the staff member, which a trigger keeps from being changed or deleted. A refund in another state answers 409 `REFUND_NOT_WAITING`. The operator who asked for the refund cannot approve it, which answers 409 `REFUND_APPROVER_IS_REQUESTER`. One operator approves, whatever the amount, until [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- A refund that a merchant may no longer ask for, after the window or past the refunds of a payment, and a refund to a payer without a wallet, are handled by an operator with evidence. Staff send such a refund with `reference`, up to 200 characters, which the refund keeps, and without it it is refused as `REFUND_EVIDENCE_REQUIRED`. A `reference` over 200 characters answers 400 `INVALID_REFERENCE`. Asking again about or closing a `NO_WALLET_TO_RECEIVE` refund without `reference` answers 409 `REFUND_EVIDENCE_REQUIRED` and changes nothing.
- The merchant sees the refunds staff asked for with `requester` and `reference` null, so no operator name reaches it. Staff see both.
- The migration `0015` adds the tables `merchant_refund_control`, `merchant_refund_control_change` and `refund_approval`, the columns `reference` and `approval_reason` of `refund`, the index `refund_of_merchant_by_time` and `scopes` of `merchant_api_key`, with a default of every scope. The release before runs on it, because it reads none of them and every new column may be null or has a default.
- Each refund is a flow of type `REFUND` under `refund-<refundId>`, with the steps `REFUND_REQUESTED` and `PAYER_REFUNDED`.
- The migration `0012` adds the totals and `payout_started_at` to `payment`, the table `refund` and `refund_id` to `review_action`. The release before runs on it, because it reads none of them.

### Webhooks to merchants

payment-service tells a merchant about its refunds with a signed `POST` to each endpoint the merchant registered, at least once. Decision [0074](decisions/0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md).

- `POST /merchants/{merchantId}/webhook-endpoints` registers `url` with a reason, `reasonCode`, `reason` and `reference` as the ask about a payout takes them, and answers 201 with the endpoint and `signingSecret`, `whsec_` and 64 hex characters, which no other answer, log or record holds. The URL is `https`, at most 2048 characters, without a user or a password, and names a host that is not `localhost`, a private, loopback, link-local or other special address. A URL that is not `https` answers 400 `WEBHOOK_URL_NOT_HTTPS`, a host that is not public 400 `WEBHOOK_URL_NOT_PUBLIC`, any other bad URL 400 `INVALID_WEBHOOK_URL`, and an eleventh enabled endpoint 409 `TOO_MANY_WEBHOOK_ENDPOINTS`.
- `GET /merchants/{merchantId}/webhook-endpoints` lists the endpoints. `POST .../{endpointId}/disable` makes one `DISABLED` and fails its pending deliveries, and `POST .../{endpointId}/rotate-signing-secret` answers a new `signingSecret` and keeps the one before valid for 24 hours, until `previousSigningSecretValidUntil`. Each takes a reason, and a disabled endpoint answers 409 `WEBHOOK_ENDPOINT_DISABLED`. `GET .../{endpointId}/changes` lists the registration, the disabling and the rotations from `webhook_endpoint_change`, with `changedBy` `STAFF` or `MEMBER`, `staff` or `member`, the reason and the URL, which a trigger keeps from being changed or deleted. A key that acts is recorded as `MEMBER` with `key:<prefix>`, a member of the customer site as `member:<membershipId>`.
- These endpoints answer the merchant with an API key of the scope `WEBHOOK`, the member that the customer site signed in as that merchant, and staff with `X-JayPay-Staff`. Without any of them they answer 401 `INVALID_API_KEY`.
- The transaction that creates a refund or changes its status publishes the event to `durably_outbox` under `merchant-webhook:<merchantId>`: `refund.created` for a new `REQUESTED` refund and for one approved out of `AWAITING_APPROVAL`, `refund.awaiting_approval`, `refund.succeeded` and `refund.refused`. Asking again and a refund to a payer without a wallet publish nothing. The dispatcher, every second in every instance, writes the event to `webhook_event`, keyed by the id of the outbox message, and a `PENDING` row of `webhook_delivery` for each `ENABLED` endpoint of the merchant, once, whichever instance takes it.
- The body is `{"id", "type", "createdAt", "data"}`, where `data` holds `refund` with its id, payment, payer, amount, fee given back, share of the merchant, status, reason, refusal and approval reasons, `afterPayout`, `requesterKind`, the memo only when the merchant asked for the refund, and its times, and `payment` with its id, request id, price, fee, totals refunded and status. It names no operator and holds no reference.
- Every second each instance takes due deliveries, at most one of each endpoint and none of an endpoint whose delivery another sender holds, by setting a lease of 60 seconds and counting the attempt in one `UPDATE`, so two instances never take the same delivery at once. It sends at most eight at a time, each in its own task with a timeout of 10 seconds for the lookup, the connection, TLS and the answer. A slow or silent endpoint holds one of the eight for at most those 10 seconds and its own next delivery for its lease, and the deliveries to the other endpoints go on. The answer is recorded only while the lease is still the one the sender took.
- A 2xx answer makes the delivery `SUCCEEDED`. Any other status, no answer, a refused address or a failed TLS handshake is retried after 30 seconds, doubling up to an hour, and the twelfth failed attempt makes it `FAILED`. A sender that dies before it records an answer leaves the lease, and the delivery is sent again with the same event id once the lease runs out, or made `FAILED` if that was its last attempt.
- `GET /merchants/{merchantId}/webhook-deliveries` lists the deliveries of a merchant, and `GET /settlement/webhook-deliveries` those of every merchant for staff, `FAILED` unless `status` names `PENDING` or `SUCCEEDED`, newest first with `size` and `before`. Each has the event, the endpoint, `attempts`, `lastStatusCode`, `lastError`, and the times. `POST .../webhook-deliveries/{deliveryId}/resend` and `POST /settlement/webhook-deliveries/{deliveryId}/resend` take a reason, write a row of `webhook_delivery_action` with the status and the attempts before, and make the delivery `PENDING` with a fresh count of attempts and the same event id. A pending delivery answers 409 `WEBHOOK_DELIVERY_PENDING`, and one of a disabled endpoint 409 `WEBHOOK_ENDPOINT_DISABLED`.
- `GET /merchants/{merchantId}/statement?from=...&to=...` answers, to the callers of the reads of a merchant with the scope `READ`, a line for each `PAID` or `SETTLED` payment of the period with its `fee`, a line for each refund that succeeded with `feeBack`, the fee given back, and the totals `sales`, `fees`, `refunds`, `feesBack` and `net`. A sale falls in the period of its request, and a refund in that of the time it succeeded. The period is at most 31 days and 10000 lines.
- payment-service serves `jaypay_webhook_deliveries_failed`, the deliveries that failed in the last 24 hours, `jaypay_webhook_deliveries_pending` and `jaypay_webhook_deliveries_pending_oldest_age_seconds`. `WebhookDeliveriesFailed` fires while the first is above 0. It also serves `jaypay_outbox_messages` and `jaypay_outbox_oldest_message_age_seconds` for its `durably_outbox`, so `OutboxMessageWaits` fires once an event has waited 5 minutes there.
- The migration `0017` adds `durably_outbox`, `webhook_endpoint`, `webhook_endpoint_change`, `webhook_event`, `webhook_delivery` and `webhook_delivery_action`, and a check of `merchant_api_key.scopes` that admits `WEBHOOK` in place of the one of `0015`. The release before runs on it, because it reads none of the tables and writes only the three scopes the new check admits.

#### Verifying a webhook

A merchant checks every request before it acts on it:

1. Read the header `JayPay-Signature`, such as `t=1765100000,v1=5f2c...,v1=9ab1...`. `t` is the time of signing in Unix seconds, and each `v1` is a signature. Right after a rotation there are two, one by the new secret and one by the one before.
2. Refuse the request when `t` is more than 5 minutes away from the clock of the merchant, so an old request sent again is not taken.
3. Compute HMAC-SHA256 with the signing secret, the whole string `whsec_...`, as the key over the bytes of `t`, a `.` and the raw body as it arrived, before any parsing, and write it as lowercase hex.
4. Take the request when the result equals any `v1`, compared in constant time, and answer a 2xx status. Answer anything else, and payment-service tries again.
5. Keep `JayPay-Event-Id` and do nothing for an id already seen, because a request can arrive more than once. `JayPay-Event-Type` repeats `type` of the body.

### Settlement

payment-service settles the paid payments at start and then 30 seconds after the last run ended. The settlement and the sweep run as two tasks, so neither waits for the other. Each run:

1. Does nothing while a payout stop is in force.
2. Reads the paid payments, the list of `GET /payment/normal-status`, and ends when there are none and no merchant is held by the reconciliation of each merchant.
3. Reads `GET /ledger/reconciliation` from money-service. When `difference`, `unbalancedEntries` or `mismatchedWalletCount` is not 0, the run pays nothing, logs an error with the reason and stores a payout stop, described below. When money-service answers an error, an empty body, a body without one of the three or nothing within the 10 seconds of the HTTP client, the run pays nothing, logs a warning and stores nothing.
4. Reconciles the payments of each merchant, described below, and reads the paid payments again without those of a held merchant. When money-service does not answer `GET /ledger/merchants`, the run pays nothing, logs a warning and stores nothing.
5. Reads each merchant's account from `GET /banking/account/{franchiseId}`, once per merchant. A payment whose merchant has no registered bank account, or whose lookup banking-service answers with an error, stays `PAID` for a later run and is logged as an error, and a payment without a registered account gets `settlement_hold = NO_BANK_ACCOUNT`. When banking-service does not answer at all or answers a body that is not JSON, the run stops there, logs an error and leaves the rest for the next run.
6. Records the payout with `POST /ledger/payouts` on money-service, with the payment id, the request id of its debit, the merchant, the `payout` and the `fee`, which moves it from the payables of the merchant to the bank transfer clearing once. A payout the ledger did not record is not sent, and the run logs a warning and leaves the payment `PAID` for the next run. When the ledger refuses it with 400 or 409, the run logs an error and stores the reason in `settlement_hold`: the `error` of the answer when it is `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` or `PAYMENT_DEBIT_OF_ANOTHER_FEE`, and `LEDGER_REFUSED` for any other refusal, such as `PAYOUT_RECORDED_OTHERWISE`. A payout the ledger records clears the hold.
7. Sends one firm banking request for that payment's `payout`, from banking-service's company account, for the payment's current payout attempt. The first run stores attempt 1 with the merchant's account of that moment, and every later run sends the stored attempt with the stored account again, under the request id `settlement-<paymentId>` for attempt 1 and `settlement-<paymentId>-<attempt>` after it, the ids settlement-service of 0.7.0 used.
8. When the bank refused the stored attempt and the merchant has registered another account since, stores the next attempt with the new account and sends it in the same run. An unanswered or confirmed attempt is never replaced, even after the merchant changes the account.
9. Only when the bank confirmed the transfer does it confirm the payout with `POST /ledger/payouts/confirm` on money-service and then settle the payment with the same `UPDATE` as `POST /payment/finish-settlement`. A payout the ledger did not confirm leaves the payment `PAID` in the bank transfer clearing, and the next run sends the same request id, which banking-service answers as a repeat, and confirms it once. A refused transfer is logged as an error and an unanswered one as a warning, and both leave the payment `PAID`.

Each attempt is one row of `payout`, the record of one transfer: `request_id`, `merchant_id`, `amount`, `bank_name`, `bank_account_number`, `payout_status`, `requested_at` and `answered_at`. `payout_payment` links the payout to the payment it covers and the attempt it is, with the key `(payment_id, attempt)`, so a payout that covers several payments later needs no new table. A run stores the attempt with `UNCONFIRMED` before it sends the transfer, in one `INSERT ... ON CONFLICT (request_id) DO NOTHING` for both rows. The bank's answer moves `payout_status` to `PAID` or `REFUSED` with `answered_at` once, through `UPDATE ... WHERE payout_status = 'UNCONFIRMED'`, and an unanswered transfer stays `UNCONFIRMED` until a later run gets the answer. Decision [0055](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0055-settlement-in-payment-service.md).

The amounts are whole won. payment-service computes the fee and the payout when it takes the payment, so the settlement does no arithmetic and pays out exactly the stored `payout`. Every run sends the same request id and the same account for an attempt, and banking-service sends a transfer once per request id, so a second run, a run on another replica or a run after an unanswered transfer never pays the same payment twice. A new attempt starts only after banking-service answered that the one before it failed, so at most one attempt of a payment can still land. `tests/settlement.rs` lets the bank stay silent for the first run, then runs the settlement four times at once and twice more, and checks that each payment lands at the bank once. It also changes the merchants' accounts after a refused payout, a payout the ledger did not confirm and an unanswered payout, and checks that only the refused one is sent again, to the new account, once.

### Reconciliation of each merchant

At start, every `PAYMENT_MERCHANT_RECONCILE_EVERY_SECONDS`, 10 to 86400 seconds and 300 in every environment, and in every settlement run before it pays out, payment-service checks that the payments of each merchant agree with the ledger and the payouts. It reads its own books first, in one read-only `REPEATABLE READ` transaction, with the largest payment id it holds, and then `GET /ledger/merchants?upTo=<that id>` from money-service page by page, so the ledger answers no payment that payment-service has not read yet. The ledger always moves before the payment does: the debit before `PAID`, the payout before the attempt, the confirmation before `SETTLED`. So each equation of the ledger allows, on top of what it expects, the amounts of the payments whose next step the ledger may already hold, the in-flight amount, and only a ledger outside that range is a mismatch.

| Equation | payment-service expects | In flight | Found |
| --- | --- | --- | --- |
| `SALES` | the amounts sent for the `SETTLED` payments, the fees of the `PAID` and `SETTLED` ones and the payouts of the `PAID` ones, each less its refunds, less what the merchant owes for refunds after its payouts | none | the amounts of the `PAID` and `SETTLED` payments less their refunds |
| `PAYABLES` | the payouts of the `PAID` and `SETTLED` payments less the shares of their `SUCCEEDED` refunds, plus the shares of the refunds the ledger has not recorded | the payouts of the `REQUESTED` payments, the shares of the `REQUESTED` refunds and the offsets of the payouts not yet recorded | the payables, the open payouts and the confirmed payouts of the merchant in the ledger |
| `OPEN_PAYOUTS` | the payouts of the `SETTLED` payments and of the `PAID` payments with an attempt | the payouts of the `PAID` payments without an attempt and of the `REQUESTED` ones | the open and the confirmed payouts of the merchant in the ledger |
| `CONFIRMED_PAYOUTS` | the payouts of the `SETTLED` payments | the payouts of the `PAID` and the `REQUESTED` payments | the confirmed payouts of the merchant in the ledger |
| `SETTLED_PAYOUTS` | 0 | none | the `SETTLED` payments without exactly one `PAID` payout, and the `PAID` payouts of payments that are neither `PAID` nor `SETTLED` |
| `FEES`, for the whole ledger | the fees of the `PAID` and `SETTLED` payments of every merchant less the fees given back by their `SUCCEEDED` refunds, plus those of the refunds the ledger has not recorded | the fees of the `REQUESTED` payments and the fees of the `REQUESTED` refunds | the fee revenue in the ledger |
| `REFUNDS` | the `SUCCEEDED` refunds of the merchant with a share | its `REQUESTED` refunds with a share | the refund entries of the merchant in the ledger |
| `RECEIVABLE` | the shares of the `SUCCEEDED` refunds after the payout less the offsets of the payouts the ledger recorded | the shares of the `REQUESTED` refunds after the payout and the offsets of the payouts not yet recorded | the receivable of the merchant in the ledger |

A mismatch is stored in `merchant_reconciliation_mismatch` with `merchant_id`, null for `FEES`, `equation`, `expected`, `in_flight`, `found`, `first_seen_at` and `last_checked_at`, one open row for each merchant and equation through a partial unique index, and logged as an error. A mismatch that the next reconciliation sees again is confirmed, and a confirmed mismatch of a merchant holds the payouts of that merchant only: settlement skips its paid payments, `GET /settlement/unpaid-payments` and `GET /merchants/{merchantId}/payments` give them the reason `MERCHANT_NOT_RECONCILED`, which comes right after a switched-off merchant, and `POST /settlement/payouts/{payoutId}/ask-again` answers 409 `PAYOUT_NOT_WAITING`. A reconciliation that no longer sees the mismatch fills `resolved_at`, which releases the payouts in the same run. A `FEES` mismatch holds no payout, because it names no merchant. `merchant_reconciliation_run` keeps `checked_at` and `up_to` of the last reconciliation. Two reconciliations at once write one after the other under an advisory lock.

- `GET /settlement/merchant-reconciliation` answers `checkedAt` and every open mismatch, each with `mismatchId`, `merchantId`, `equation`, `expected`, `inFlight`, `found`, `firstSeenAt`, `lastCheckedAt` and `holdsPayouts`. The admin console routes it for every staff role.
- `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` reads `reasonCode`, `reason` and an optional `reference` and names the staff member as the ask about a payout does, writes a row to `review_action` with `merchant_id`, no `payment_id`, the action `RECONCILE_AGAIN` and the status before, `NOT_CHECKED`, `RECONCILED` or `NOT_RECONCILED`, and reconciles every merchant once. It answers the merchant as `GET /merchants/{merchantId}/reconciliation` does, with its open `mismatches`, and 503 `LEDGER_NOT_READ` when money-service does not answer. It changes no money and no entry: a mismatch is fixed by a new entry in the ledger or by a payment that moves on, and this action only saves the wait for the next reconciliation. The admin console routes it for an operator or an admin.
- `GET /merchants/{merchantId}/reconciliation` answers `merchantId`, `status`, `NOT_CHECKED` before the first reconciliation, `RECONCILED`, or `NOT_RECONCILED` while a confirmed mismatch holds its payouts, `checkedAt`, and `since`, when the oldest confirmed mismatch of the merchant was first seen. It answers the same callers as the other reads of a merchant.
- After every reconciliation payment-service serves `jaypay_merchant_reconciliation_mismatched_merchants`, the merchants held, `jaypay_merchant_reconciliation_oldest_mismatch_age_seconds`, the age of the oldest confirmed mismatch, `FEES` included, 0 when there is none, and `jaypay_merchant_reconciliation_timestamp_seconds`, when the last reconciliation of any instance ended. None of them exists before the first reconciliation. In `alerts.yml`, `MerchantPaymentsDoNotReconcile` fires while a merchant is held, `MerchantMismatchUnresolved` while a confirmed mismatch is older than an hour, and `MerchantsNotReconciled` once no instance has reconciled for 15 minutes, or for 5 minutes no instance reports a reconciliation at all.

`tests/merchant_reconciliation.rs` breaks each equation, by changing the answer of the stand-in ledger or a row of the `payment` or `payout` table, and checks that the mismatch is stored, that the gauges show it, that only that merchant is held with its reason, that the mismatch is resolved and the payout sent once the books agree again, and that payments in flight raise no mismatch. `tests/orders_of_events.rs` checks at the end of every case that every merchant reconciles.

### Payout stop

Money that leaves fails closed. A run that cannot read the reconciliation pays nothing out in that run and stores nothing, so payouts go on once money-service answers again. A run that finds the ledger off stores a row in `payout_stop` with `reason` and `stopped_at`, and pays nothing out until an admin lifts the stop, even after the ledger reconciles again. Payments and top-ups go on while payouts are stopped. A lift fills `lifted_by`, `lift_reason` and `lifted_at` of that row in one `UPDATE ... WHERE lifted_at IS NULL`, and no row is deleted, so the table keeps every stop and every lift. The next run after the lift reads the reconciliation again and stops again when the ledger is still off. A partial unique index keeps at most one stop in force, and runs that stop at once store it through `INSERT ... ON CONFLICT DO NOTHING`, so they store one row. A check constraint keeps the three lift columns empty together, or filled together with a name and a reason that are not blank. Decision [0056](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0056-payout-stop-on-an-unreconciled-ledger.md).

- `GET /settlement/payout-stop` answers `{"stopped":<true|false>,"reason":…,"stoppedAt":…,"liftedBy":…,"liftReason":…,"liftedAt":…}` from the newest stop, with `stopped` true while it is in force, and all other fields null when there has never been a stop. The admin console routes it for every staff role.
- `POST /settlement/payout-stop/lift` takes `{"reason":"<1 to 1000 characters>"}` and answers with the lifted stop. The staff member who lifts it is the `X-JayPay-Staff` header, which the gateway fills from `preferred_username` of the staff token. A request without the header answers 403 `STAFF_NOT_NAMED`, a reason that is missing, blank or longer answers 400 `LIFT_REASON_REQUIRED`, and a lift while no stop is in force answers 409 `PAYOUTS_NOT_STOPPED`. The admin console routes it only for an admin.
- The gauge `jaypay_settlement_payouts_stopped` is 1 while a stop is in force and 0 otherwise. payment-service sets it each time it reads the newest stop, at every settlement run and every `GET /settlement/payout-stop`, and when it stores or lifts a stop, so a scrape can show a value up to 30 seconds old. The alert `SettlementPayoutsStopped` in `infra/docker/prometheus/alerts.yml` fires while it is 1.
- After every run payment-service reads the paid payments that are not paid out and serves two gauges for each reason, `jaypay_settlement_unpaid_payments{reason}`, how many wait, and `jaypay_settlement_oldest_unpaid_payment_age_seconds{reason}`, how long the oldest has waited since it was paid, 0 when none waits. A read that fails keeps the values of the read before. The reasons are `MERCHANT_SWITCHED_OFF`, `NO_BANK_ACCOUNT`, `LEDGER_REFUSED`, the four refusals of the ledger that name the debit of the payment, `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` and `PAYMENT_DEBIT_OF_ANOTHER_FEE`, `PAYOUT_UNCONFIRMED`, `PAYOUT_REFUSED`, `PAYOUT_NOT_SETTLED`, the bank paid and the ledger has not confirmed it or the payment is not stored as settled, `NOT_TRIED`, no run got to it, which is the reason of every payment that came in while the payouts are stopped, `REFUND_IN_PROGRESS`, a refund of it or a refund after a payout of its merchant waits for the ledger or for a wallet, and `MERCHANT_BALANCE_NEGATIVE`, its merchant owes more for refunds after its payouts than its payouts not started are worth. A payment has one reason: the merchant switched off first, then a merchant that does not reconcile, then a refund in progress, then a negative balance, then the state of its last payout, then the hold. `PaidPaymentNotPaidOut` fires for a reason whose oldest payment has waited more than an hour, and `PaymentDebitDoesNotMatchTheLedger` fires at once while a payment waits for one of the four `PAYMENT_DEBIT_` reasons, because the next run gets the same refusal, see decision [0063](decisions/0063-a-payout-whose-payment-debit-the-ledger-does-not-hold-is-refused.md).
- `GET /settlement/unpaid-payments` lists every `PAID` payment by `paymentId`, each with `paymentId`, `requestId`, `franchiseId`, `amount`, the payout, `reason`, `paidAt`, `waitingSeconds` and `payoutId` and `payoutStatus` of its last payout, null when none was sent. It reads the partial index `payment_paid`, which holds only the `PAID` rows. `GET /settlement/payouts?status=<UNCONFIRMED|PAID|REFUSED>` lists the newest 200 payouts of a status through the index `payout_status_and_id`, each with `payoutId`, `requestId`, `paymentId`, `attempt`, `merchantId`, `amount`, `bankName`, `bankAccountNumber`, `payoutStatus`, `paymentStatus`, `lastAttempt`, `requestedAt`, `answeredAt` and `waitingSeconds`, and answers 400 `PAYOUT_STATUS_UNKNOWN` to another status. The admin console routes both for every staff role and shows them on the Payouts page.
- `POST /settlement/payouts/{payoutId}/ask-again` sends the transfer of an `UNCONFIRMED` payout to banking-service once more under the request id it always had, and then does what a run does with the answer: a confirmed payout is confirmed in the ledger and the payment settled. It answers the payout as it is afterwards. It reads `reasonCode`, `reason` and an optional `reference` and names the staff member as the retry of a payment review does, and writes a row to `review_action` with `payout_id` and the action `ASK_BANK_AGAIN` before it asks the bank. It answers 409 `PAYOUT_NOT_WAITING` when the payout is not `UNCONFIRMED`, is not the last attempt of its payment, its payment is not `PAID` or its merchant is switched off, 409 `PAYOUTS_STOPPED` while a payout stop is in force or the ledger does not reconcile, which stores the stop as a run does, and 503 `LEDGER_NOT_READ` when the reconciliation cannot be read, because the same request pays when the bank never got the first one. No action sends a payout under a new request id or closes one by hand, decision [0058](decisions/0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md). The admin console routes it for an operator or an admin.
- The gauge `jaypay_payment_sweeps_given_up` counts the payments that are still `REQUESTED` after the sweep tried them 5 times, which it no longer tries. payment-service sets it after every sweep, and `PaymentSweepGaveUp` fires while it is not 0. A repeat of the request still finishes such a payment, and the gauge falls.

`tests/settlement.rs` answers the reconciliation with each of the three counts off and checks that the run sends no payout and stores the stop with its reason, and with 500, an empty body, `{}`, a missing count, a body that is not JSON and no answer within the timeout, and checks that the run sends no payout and stores no stop. It runs four runs at once on a ledger that is off and checks one stop, keeps the stop through a run on a ledger that reconciles again, refuses lifts without a reason or a name, and checks that the run after a lift pays and that a later stop keeps the lift. `make smoke` checks that a stack whose ledger reconciles has no stop in force, that an operator may not lift one and that an admin is answered `PAYOUTS_NOT_STOPPED`, which shows that the gateway names the admin.

The tests in `backend/services/payment-service/tests` run against PostgreSQL in a container started by Testcontainers. `java_schema.rs` starts the Java image of 0.9.0 on the same database to show that each version runs on the schema the other left, and that both answer the same history, merchants, payout stop and refusals. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

`tests/failpoints.rs` names the place where a process dies. With the Cargo feature `failpoints`, which only the tests turn on and no image is built with, the `fail-parallel` crate stops a process at the fail points of `payment_service::failpoints`, one before and one after each change of state and each call to another service:

| Where | Fail points |
| --- | --- |
| A payment request | `payment-before-claim` and `payment-after-claim` around the commit that stores the payment as `REQUESTED`, `payment-before-debit` and `payment-after-debit` around `POST /money/decrease`, `payment-before-conclude` and `payment-after-conclude` around the commit of `PAID` or `FAILED` |
| The sweep | `sweep-before-pick` and `sweep-after-pick` around the `UPDATE` with which the sweep picks and counts one payment, then the fail points of the debit and of the conclusion of that payment |
| The retry of a review | `review-before-note` and `review-after-note` around the commit of the row of `review_action`, then the fail points of the debit and of the conclusion |
| An ask about a payout | `ask-before-note` and `ask-after-note` around the commit of the row of `review_action`, then the fail points of a settlement run from the transfer on |
| A settlement run | `settlement-before-reconciliation` and `settlement-after-reconciliation` around `GET /ledger/reconciliation`, `settlement-before-stop` and `settlement-after-stop` around the commit of a payout stop, `settlement-before-account` and `settlement-after-account` around `GET /banking/account/{membershipId}`, `settlement-before-record` and `settlement-after-record` around `POST /ledger/payouts`, `settlement-before-attempt` and `settlement-after-attempt` around the commit of a payout attempt, `settlement-before-transfer` and `settlement-after-transfer` around `POST /banking/firmbanking/request`, `settlement-before-answer` and `settlement-after-answer` around the commit of the answer of the bank, `settlement-before-confirm` and `settlement-after-confirm` around `POST /ledger/payouts/confirm`, `settlement-before-settle` and `settlement-after-settle` around the commit of `SETTLED` |
| A refund | `refund-before-ask` and `refund-after-ask` around the transaction that stores the refund and the totals of its payment, `refund-before-ledger` and `refund-after-ledger` around `POST /ledger/refunds`, `refund-before-conclude` and `refund-after-conclude` around the commit of its outcome, and in the sweep `refund-sweep-before-pick` and `refund-sweep-after-pick` around the `UPDATE` that picks one `REQUESTED` refund. `refund-before-staff` and `refund-after-staff` sit around the commit of the action of an operator |

The tests stop the process at each of them and check that a repeat of the request, the sweep or the retry of an operator ends the payment with one debit or none, that the next settlement run pays the merchant out once, that a run that died while the bank lost its answer does not go on to a second account, that a refused payout is replaced once on the new account, and that a run that died around the payout stop sent nothing and left one stop. Another test stops a sweep of two payments after it counted the first and before the debit call for it, and checks that the second lost no sweep, and one lets the store fail for the first status change of a sweep and checks that the sweep still finishes the other payment.

`tests/orders_of_events.rs` is a property test of the `proptest-state-machine` crate against a real PostgreSQL and stand-ins for money-service and the bank that keep their own books by request id. Each case draws up to 30 events: a payment in up to three copies at once, its repeat, two payments of one member at once, a request, a sweep, a retry of an operator or a settlement run that dies at a fail point, a top-up of the wallet, sweeps and settlement runs, alone or several at once, a run that stalls in the call to the bank before or after the bank acted while another run settles, while the merchants change their accounts or while they are switched off, a merchant that changes its account, a merchant that is switched off or on with another fee rate, an admin who lifts the payout stop, a money-service that debits, refuses for the balance, does not answer, or debits and loses its answer, a ledger that records or confirms a payout, does not answer, or acts and loses its answer, a reconciliation that is balanced, off or unread, a refund by staff of an amount or of all that is left, in one or two copies under one `Idempotency-Key` or dying at a fail point of a refund, a ledger that records a refund, does not answer, or records it and loses its answer, a refund sweep that runs or dies at a fail point, and a bank that confirms, refuses, does not answer, or pays and loses its answer. After every event it checks that each payment debited its payer at most once and by its price, that at most one payout landed at the bank for it over all its attempts, by the stored payout and on the stored account, that its fee and payout add up to its price, that an attempt was replaced only after the bank refused it, that nothing went to the bank while a payout stop was in force or the ledger was off or unread, nor for a merchant that was switched off before the run read its list, that the status agrees with the money, that the refunds of a payment stay within its price and its fee, match its totals, reach the payer once and only through the ledger, and that a refund the ledger recorded is never refused, and that the debits less the refunds equal the payouts that landed, the fees kept and the payouts still owed. Then every call answers again, every request is repeated and the sweep and the settlement run, and it checks that each payment ended as `FAILED` or `SETTLED`, or as `PAID` refunded down to the fee it keeps, or waits in the review list, behind the payout stop, behind a switched-off merchant or behind a payout the bank refused on the account the merchant still has. Then the stop is lifted, the merchants are switched on and register another account, and every payment and every refund must end. A failure prints the invariant, the shortest order of events that breaks it, the payments, attempts and books it left, and the command that repeats the run with `PROPTEST_RNG_SEED`. It runs 128 cases, and `PROPTEST_CASES` sets another number. It draws no fee rate of 100 percent, because a payment whose payout is 0 never settles: money-service records no payout of 0.

### Logs, traces and metrics

The service logs, traces and serves `http_server_requests_seconds`, `http_client_requests_seconds` and the `db_pool_connections_*` gauges the way remittance-service does, and `jaypay_settlement_payouts_stopped` as above. It serves `kafka_producer_records_sent_total`, with the label `topic`, for the flow steps Kafka took from it, which the panel Kafka records sent per second reads.

### Endpoints

- `POST /payment/request` takes a payment from the paying member's wallet. It reads a JSON body and answers 415 to a form.
- `GET /payment/normal-status` returns the paid payments that wait for settlement.
- `GET /payment/reviews` lists the payments the sweep gave up on, the `REQUESTED` ones that used all their sweeps, oldest first, each with `paymentId`, `requestId`, `requestMembershipId`, `franchiseId`, `amount`, `state`, `requestedAt`, `ageSeconds`, `attempts` and `lastError`.
- `POST /payment/reviews/{paymentId}/retry` sends the debit `payment-<paymentId>-decrease` once more, which debits once, and answers the payment as it is afterwards, `PAID`, `FAILED` or still `REQUESTED`. It reads `reasonCode`, `reason` and an optional `reference` and refuses as the review actions of remittance-service do, and writes a row to `review_action` before it sends the debit, so a retry that cannot be recorded sends nothing. A trigger refuses every update and delete of that table. No action closes such a payment without the answer of money-service, because nobody knows whether the payer was debited.
- `GET /payment/history/{membershipId}` returns the newest payments a member made.
- `POST /payment/finish-settlement` marks one paid payment as settled. Nothing in this release calls it.
- `GET /merchants/{merchantId}` returns the fee rate and the status of a merchant to staff and to the merchant itself.
- `GET /merchants/{merchantId}/payments` lists the payments a merchant received, newest first, a page at a time.
- `GET /merchants/{merchantId}/payments/summary` sums the sales, fees, payouts and payouts not made of a merchant in a period.
- `GET /merchants/{merchantId}/payouts` lists the payouts of a merchant, newest first, a page at a time.
- `PUT /merchants/{merchantId}` changes the fee rate and the status of a merchant.
- `POST /merchants/{merchantId}/api-keys` creates an API key of a merchant and shows it once.
- `GET /merchants/{merchantId}/api-keys` lists the keys of a merchant without the keys themselves.
- `DELETE /merchants/{merchantId}/api-keys/{keyId}` revokes a key.
- `POST /checkout/sessions` opens a checkout session for an order of the merchant the key belongs to.
- `GET /checkout/sessions/{sessionId}` returns a session to its merchant.
- `GET /payment/checkout/{sessionId}` returns a session to the checkout screen.
- `POST /payment/checkout/{sessionId}/approve` pays a session from the wallet of the member who approves it.
- `GET /settlement/payout-stop` returns the newest payout stop and whether it is in force.
- `POST /settlement/payout-stop/lift` lifts the payout stop in force with a reason.
- `GET /settlement/merchant-reconciliation` lists the open mismatches between the payments of a merchant and the ledger.
- `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` reconciles the merchants once more with a reason.
- `GET /merchants/{merchantId}/reconciliation` tells a merchant whether its payments reconcile.
- `POST` and `GET /merchants/{merchantId}/webhook-endpoints`, `POST .../{endpointId}/disable`, `POST .../{endpointId}/rotate-signing-secret` and `GET .../{endpointId}/changes` manage the webhook endpoints of a merchant.
- `GET /merchants/{merchantId}/webhook-deliveries` and `POST .../{deliveryId}/resend` list and resend the webhook deliveries of a merchant, and `GET /settlement/webhook-deliveries` and `POST /settlement/webhook-deliveries/{deliveryId}/resend` those of every merchant for staff.
- `GET /merchants/{merchantId}/statement` lists the sales and the refunds of a merchant in a period with their fees.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- The paying member comes from the request body, not from a token, so a caller can pay from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- Payments from before the `payment` table stay in the old `payment_request` table, which payment-service no longer reads, so they are not paid out.
- Nothing returns the money of a `PAID` payment to the wallet. There is no refund or cancellation.
- A merchant switched off after a settlement run read the list still gets the payouts of that run. A payout the bank did not answer before the merchant was switched off is asked again only once the merchant is switched on.
- The payout account is not part of the merchant record. The settlement pays the account the merchant registered in banking-service.
- A payout the bank refuses keeps its payment `PAID` until the merchant registers another account. A refusal for a reason that passes, with the same account, is never sent again.
- An unanswered payout is sent to the account it was first sent to, even after the merchant changes the account, until the bank answers.
- The attempts settlement-service of 0.7.0 stored stay in its `settlement` database, which payment-service does not read. payment-service starts each payment it finds `PAID` at attempt 1, under the same request ids. A payment that 0.7.0 sent to an account the merchant has changed since gets `REQUEST_ID_REUSED` from banking-service, so it stays `PAID` with an `UNCONFIRMED` payout for an operator, and nothing is paid twice.
- The payout stop reads the reconciliation once, at the start of a run. A ledger that goes off during the run is found by the next run, and the payouts of that run are sent.
- money-service builds the reconciliation from several queries, so a top-up or a payment that commits between them can show a difference that is not there. That stops the payouts until an admin lifts the stop.
- A money-service that does not answer, during a restart or a rollout, stops the payouts when a payment is due in that time.
- No admin console screen shows or lifts the payout stop yet ([#315](https://github.com/chrysaor/JayPay/issues/315)). An admin calls the routes of the console directly.
- The gauge keeps its last value while the `payment` database does not answer, and an instance learns of a stop or a lift that another instance stored only at its next settlement run.
- A payment that money-service did not confirm within its sweeps waits for an operator or a repeated request. The admin console does not show it. An operator finds it in the error log, or in the `payment` table by the status `REQUESTED` and `sweep_attempts` at five.
- A process that dies between the count of a sweep and the debit call that sweep would have sent uses one of the five sweeps of that one payment without a call. The count comes first so that no call goes out uncounted. A payment whose process died there five times is listed for review with five attempts although fewer calls were sent.
- The gateway routes no endpoint of the API keys and the checkout sessions, and payment-service itself does not check who creates, lists or revokes a key beyond the mark of the customer site, as it does not check who changes a merchant. The routes, the checkout screen, the SDK and the shop are the next steps of [#201](https://github.com/chrysaor/jaypay-rs/issues/201).
- A member whose balance is below the amount of a session cannot try the same session again. The merchant opens another one under another `orderId`.
- A session whose payment money-service never confirmed stays `OPEN` after its 15 minutes, with a `paymentId`, until the same member approves it again or an operator finishes the payment.
- A member who holds the id of a session can end it as `FAILED` by sending `POST /payment/request` with that id for another merchant or amount. It costs that member the payment and pays the session nothing.
- Nothing calls the merchant when a session is paid. The merchant reads the session, and the webhook is a later step of #201.
- The rows of `merchant_api_key` and `checkout_session` are never deleted.
- A merchant can receive a webhook event more than once, and the events of one merchant can arrive out of order while an earlier one waits for a retry. An endpoint that keeps failing stays `ENABLED`, and nothing disables it on its own. A new `PAYMENT_WEBHOOK_ENCRYPTION_KEY` cannot open the signing secrets sealed with the old one, so every endpoint then needs a rotation. The rows of the webhook tables and of `durably_outbox` are never deleted. The consoles of the merchant and of staff do not show the endpoints, the deliveries or the statement yet.
- A merchant does not see since when and why it is switched off, only that it is, and a refused payout has no `refusalCode` yet: payment-service stores neither.
- The summary and the lists put a payment in the period of its request, not of its approval or its payout, so a payment the sweep finished after midnight counts on the day it was requested.
- The customer site routes the reads of a merchant for every signed-in member, and a member that is not a merchant reads empty lists and zeros of its own number.
- The reconciliation of each merchant holds the payouts only after it sees a mismatch twice, so the payouts of a settlement run between the two are sent. It reads the whole `payment` table and every merchant of the ledger, in each settlement run and on its own schedule, in every instance. A mismatch smaller than a payment in flight hides until that payment moves on. `SALES` holds by itself while the check constraint `payment_fee_and_payout_make_the_price` holds, so only a change of the schema breaks it. A `SETTLED` payment without an attempt, such as one that `POST /payment/finish-settlement` or a payment-service before 0.8.0 settled, is a `SETTLED_PAYOUTS` mismatch, and a payout the ledger recorded with an opening entry, `opening:payment:<paymentId>`, is a `FEES` mismatch, because the fee of its payment never entered the fee revenue. The ledger is not compared with what banking-service sent ([#279](https://github.com/chrysaor/jaypay-rs/issues/279)), and no admin console screen shows the mismatches yet ([#288](https://github.com/chrysaor/jaypay-rs/issues/288)). See decision [0068](decisions/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md).
- The price limit, the default fee rate, the lifetime of a checkout session and the timing of the sweep and the settlement are constants in `backend/services/payment-service/src/lib.rs`, so changing them takes a new image. The Java version read them from `PAYMENT_AMOUNT_MAX`, `PAYMENT_FEE_RATE_BASIS_POINTS` and `payment.*`.

## money-aggregation-service

Sums the wallet balances of the members at one address. It is the first service in Rust.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 4 MiB after 3,200 requests |
| Database | none |
| Calls | `membership-service`, `money-service` |
| Called by | `gateway` |
| Kafka | none |
| Other stores | none |
| Configuration | `SERVICE_MEMBERSHIP_URL`, `SERVICE_MONEY_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. It has no secret. |

money-aggregation-service calls membership-service to list the members at an address and money-service to read their balances. The code is in `backend/services/money-aggregation-service`, and the HTTP server, the HTTP client, the management port, the metrics and the logs come from the crate `backend/libs/common` that every Rust service shares.

### What it does

The service reads the member ids at the address from `GET /memberships/address/{addressName}`, with the address as one encoded path segment. It asks `POST /money/member-money` for their wallets in batches of at most 100 ids and returns the sum of the balances. It asks for no balance when nobody lives at the address and returns 0. The admin console shows this sum next to the one from money-query-service.

When either service does not answer, answers a status other than 2xx, an empty body or a body that is not the JSON it expects, the request answers 503 with the error `MONEY_SUM_NOT_CONFIRMED`, and the same request sent again reads the whole sum again. A call gives up after 2 seconds to connect and 10 seconds in all. A request without `address` answers 500, as the Java version did.

### Logs, traces and metrics

The service writes one JSON line per log event to stdout, with `timestamp`, `level`, `target`, `message`, the `fields` of the event, and the `trace_id` and `span_id` of the request it belongs to. It sends its spans over OTLP HTTP to the Collector and carries the trace to membership-service and money-service in the `traceparent` header. It sends no logs over OTLP. The Collector reads the lines from the container log file, see [The Collector reads the stdout of a Rust service](#the-collector-reads-the-stdout-of-a-rust-service), and writes them to `otel.otel_logs`, where the Grafana dashboards of logs and traces show them as they show the logs of a Java service.

#### The Collector reads the stdout of a Rust service

`infra/docker/otel-collector/config.yaml` has a `file_log` receiver next to the `otlp` one, and both feed the logs pipeline that writes to ClickHouse. Of each JSON line it takes `timestamp` as the time of the record, `level` as `SeverityText` and its severity number, `trace_id` and `span_id` as `TraceId` and `SpanId`, `target` as `ScopeName`, which the dashboards show as the logger, `message` as `Body`, and each of the `fields` as an attribute. A line that is not JSON, such as a panic message on stderr, is stored with the whole line as `Body` and the time the container runtime wrote it. The resource carries `service.name` and `deployment.environment.name`, so the same queries find a Rust service and a Java service by `ServiceName` and the Environment variable.

The receiver `file_log` reads the services that `infra/docker/service-images.yaml` names. A second receiver, `file_log/components`, reads every other container, see [The Collector reads the other containers too](#the-collector-reads-the-other-containers-too).

| | Compose | Cluster |
| --- | --- | --- |
| Files | every `/var/lib/docker/containers/*/*-json.log`, mounted read-only | `/var/log/pods/*/<service>/*.log` of each service, rendered from `service-images.yaml` |
| Which lines are kept | lines whose container has the label `jaypay.logs=stdout`, which `backend/Dockerfile` sets on every Rust image and the `labels` option of the `json-file` driver writes into each line | every line of the files above |
| `service.name` | the label `com.docker.compose.service` | the container name |
| `deployment.environment.name` | `compose` | the namespace |
| The Collector runs as | `0:0` with no capability, a read-only root file system and `no-new-privileges`, because only root can list `/var/lib/docker/containers` | `10001:10001` with the supplemental group `0`, a DaemonSet with one pod on each node |

In Compose the Collector reads the log file of every container on the Docker host and drops the lines without the label, the containers of other projects included. In the cluster `file_log` opens only the files of the services. A new service gets an entry in `service-images.yaml`: the image brings the label in Compose, and the chart adds its pod logs in the cluster. The receiver keeps its place in each file in `/var/lib/otelcol`, the named volume `otel-collector-state` in Compose and an emptyDir in the cluster, so a Collector that restarts goes on where it stopped, in Compose also after `docker compose down` and `up`. A new pod in the cluster reads the files from their start again and stores the lines that are still there a second time, see decision [0024](decisions/0024-the-collector-keeps-its-place-in-a-volume-in-compose.md). `make verify STEPS=charts` runs the Collector image of `infra/docker/otel-collector/Dockerfile` on log files in both formats, the Docker `json-file` format and the CRI format, with the configuration of Compose and the rendered one of the cluster, and fails when a record misses a field or a line of a container without the label is stored.

#### The Collector reads the other containers too

The receiver `file_log/components` collects the logs of everything else the stack runs: PostgreSQL, Kafka, Keycloak, Vault, ClickHouse, Prometheus, Grafana, the gateway, the frontend sites and the jobs that run once. It parses nothing. Each line is stored as it was written, JSON or not, with the time the container runtime gave it, no level and no trace id. Its resource carries `service.name`, `deployment.environment.name` and `jaypay.logs=component`, which tells it from a service line. One thing is dropped: the two lines with the unseal key and the root token that Vault in dev mode prints at its start. Whatever else a component prints is stored, a secret too. `make smoke` and `make k8s-smoke` read every stored log line and span at their end and fail when one holds a value of `infra/docker/.env` whose key is not a user name, so a secret of the stack that reaches the store is found there. A secret that is not in that file is not.

| | Compose | Cluster |
| --- | --- | --- |
| Which containers | those with the label `jaypay.logs=component`, which `compose.yaml` sets on every container but the Collector and the services | every container on the node but the services, the Collector and what `skippedLogs` of `deploy/envs/platform/dependency/otel-collector.yaml` names as `<namespace>/<container>`: Argo CD, the Envoy Gateway controller, `kube-system` and the storage provisioner. `kubectl logs` reads those |
| `service.name` | the label `com.docker.compose.service` | the container name, so an init container has its own name |
| `deployment.environment.name` | `compose` | the namespace, such as `platform` or `local`, and `envoy-gateway-system` for the proxies of the gateway |

The Collector does not collect its own log. A line about a failed export would otherwise be exported again.

The dashboard **JayPay logs** has the variable Containers, which shows the services, the dependencies or both, and starts with the services. `make verify` runs both receivers against log files of each kind, and the smoke test checks that PostgreSQL, Keycloak and Kafka have lines in ClickHouse and that the Collector has none.

The management port serves `http_server_requests_seconds` and `http_client_requests_seconds` with the labels `method`, `uri`, `status` and `outcome`, so the panels of the dashboard Service overview that read them show this service. The pool and Kafka panels show nothing for it.

### Endpoints

- `POST /money/aggregation/get-money-sum-by-address` returns the sum of the balances at one address.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- PostgreSQL still creates the database `money_aggregation`, which no service uses.

## money-query-service

Read model of the money that saga top-ups added per address, kept in PostgreSQL.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | PostgreSQL `money_query`, tables `region_total`, `region_daily_total`, `durably_inbox` and `kafka_consumer_offset` |
| Calls | `membership-service` |
| Called by | `gateway` |
| Kafka | Consumes `jaypay.wallet.recharged` in the group `money-query-service` |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_MEMBERSHIP_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

money-query-service calls `GET /memberships/{membershipId}` on membership-service to read the address of the member of each top-up. When membership-service fails or does not answer, it asks again every 2 seconds for 15 seconds, and the records behind wait. After that time it leaves the top-up out of the region total and logs one `ERROR` with the recharge id, the member and the amount. A top-up of a member that does not exist or has no address is left out with a `WARN`. The code is in `backend/services/money-query-service`, see decision [0014](decisions/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md).

### What it does

- It reads the top-ups from the Kafka topic `jaypay.wallet.recharged` that money-service writes, with the consumer of `backend/libs/common/src/consumer.rs` that event-flow-service uses, and keeps its offsets in `kafka_consumer_offset` under the group `money-query-service`.
- For each top-up, in one transaction, it records the `messageId` of the message in `durably_inbox` and adds the amount to `region_total`, keyed by the address, and to `region_daily_total`, keyed by the address and the UTC day of `rechargedAt`. A message that arrives twice, or that two instances handle at once, is counted once. A record in `durably_inbox` is kept 30 days, more than four times what Kafka keeps a message, and every hour each instance deletes what is older, see decision [0022](decisions/0022-ended-sagas-and-handled-messages-are-kept-30-days.md).
- A record that is not JSON of a whole top-up is skipped with a `WARN`.
- A charge the bank confirmed but the saga rolled back never increased the wallet, so it is not counted.
- The HTTP endpoint reads the total of an address from `region_total` and returns 0 when there is none.
- The first migration is the Java 0.9.0 schema with `if not exists`, so the service takes over a database the Java version made. `tests/java_schema.rs` migrates the schema of 0.7.0 with its rows and checks that what only the Java version read is gone. `tests/kafka.rs` sends top-ups through the Kafka transport of money-service and checks that each is counted once, also after the offsets are lost.

### Endpoints

- `GET /money/query/get-money-sum-by-address/{address}` returns the total that saga top-ups added for one address.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

### Known limitations

- Only saga top-ups reach the read model. `POST /money/increase` writes no record, so the total can differ from the sum that money-aggregation-service returns.
- The totals count from zero. The totals of the Java version stayed in DynamoDB, which the stack no longer runs, see decision [0015](decisions/0015-the-stack-runs-every-service-from-the-rust-images.md).

## event-flow-service

Read model of the flows that move money: it collects the step records of each saga top-up, remittance, payment and settlement and serves the flows to the admin console.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m`. The process held 7 MiB while it read 284,803 records again, which took 141 seconds |
| Database | PostgreSQL `event_flow`, tables `flow_step`, `flow` and `kafka_consumer_offset` |
| Calls | none |
| Called by | `gateway` |
| Kafka | Consumes `jaypay.flow.events` in the group `event-flow-service` |
| Other stores | none |
| Configuration | `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. The secret is `DATABASE_PASSWORD`. |

The code is in `backend/services/event-flow-service`, in the layers `domain`, `application` and `adapter`, and the HTTP server, the database pool, the Kafka consumer, the management port, the metrics and the logs come from `backend/libs/common`.

### What it does

Each service that takes part in a flow writes one JSON record to `jaypay.flow.events` for each step, keyed by the flow id, so the steps of one flow stay in order on one partition, with `FlowEvents` in `backend/libs/common/src/flow.rs`. A record holds `flowType`, `flowId`, `step`, `service`, `outcome`, `reason`, `occurredAt`, `membershipId` and `amount`, and nothing else: no name, email, address or account number. The flow id of a top-up, a remittance and a payment is its request id, and the flow id of a settlement is `settlement-<paymentId>`, the request id of its payout. The member id of a remittance is the sender, of a payment the payer and of a settlement the merchant. A producer never waits long for Kafka and never fails the money for it, so a Kafka outage loses flow records but never stops or changes the money. A service counts the steps it dropped in `flow_steps_dropped_total`, labelled `reason`, and [message-guarantees.md](message-guarantees.md) says which message of the services is sent at least once and which is best effort.

| Step | Service | Outcome |
| --- | --- | --- |
| `RECHARGE_REQUESTED` | money-service | succeeded, or failed when the member has no registered bank account |
| `MEMBERSHIP_CHECKED` | money-service | succeeded, or failed for a member that does not exist or is not valid |
| `BANK_ACCOUNT_CHECKED` | money-service | succeeded, or failed when the bank does not confirm the account |
| `BANK_CHARGED` | money-service | succeeded, in progress while the bank has not answered, or failed when it refused |
| `WALLET_INCREASED` | money-service | succeeded, which ends the flow |
| `RECHARGE_FAILED` | money-service | failed, with the reason the saga gave up |
| `CHARGE_ROLLED_BACK` | money-service | succeeded, in progress or failed, for the refund of a charge |

| Remittance step | Outcome |
| --- | --- |
| `REMITTANCE_REQUESTED` | succeeded, or failed when the sender, the receiver or the receiving bank account is not valid |
| `SENDER_DEBITED` | succeeded, or failed when money-service refused to take the amount from the sender's wallet |
| `RECEIVER_CREDITED` | succeeded, which ends a remittance to a member, or failed when money-service refused to add the amount |
| `BANK_TRANSFERRED` | succeeded, which ends a remittance to a bank account, or failed when the bank refused the transfer |
| `SENDER_REFUNDED` | succeeded once the amount is back in the sender's wallet |

| Payment step | Outcome |
| --- | --- |
| `PAYMENT_REQUESTED` | succeeded, or failed when the payer or the merchant is not valid |
| `PAYER_DEBITED` | succeeded, which ends the payment, or failed when money-service refused to take the price |

| Settlement step | Outcome |
| --- | --- |
| `SETTLEMENT_STARTED` | succeeded, or in progress while the merchant has no registered bank account |
| `MERCHANT_PAID_OUT` | succeeded, or failed when the bank refused the payout |
| `PAYMENT_SETTLED` | succeeded once payment-service marked the payment settled, which ends the flow |

money-service publishes every top-up step, remittance-service every remittance step and payment-service every payment and settlement step. A step whose call got no answer publishes nothing until the retry gets one.

The service stores each step once per flow and step. A record that Kafka delivers again keeps the first copy, and a record that is not a well formed step is logged at `WARN` and skipped: a record that is not JSON, a flow type, step or outcome it does not know, a step that belongs to another type of flow, a missing time, a blank flow id or service, and a value longer than its column. After each step it recomputes the flow from all its steps in the same transaction, under a PostgreSQL advisory lock on the flow, so steps of one flow that arrive at once leave a summary of all of them: failed once any step failed, succeeded once its last step succeeded (`WALLET_INCREASED`, `RECEIVER_CREDITED`, `BANK_TRANSFERRED`, `PAYER_DEBITED` or `PAYMENT_SETTLED`), in progress otherwise.

The steps of a flow are in the order their flow type defines, the order `FlowStep` in `backend/services/event-flow-service/src/domain.rs` declares them, and not in the order of `occurredAt`. Each `occurredAt` comes from the clock of the service that reported the step, and a clock can step back, so the times of two steps can run backwards. The last step and the first failed step follow the same order. The start time of a flow is its earliest `occurredAt` and its last time the latest. Times are kept to the microsecond, rounded half up, and answered like `Instant.toString` of Java, so a time with milliseconds shows three digits.

The consumer in `backend/libs/common/src/consumer.rs` keeps the next offset of each partition in the table `kafka_consumer_offset` of the service's own database, and not in a Kafka consumer group. It reads every partition of the topic, finds a partition that appears later within 5 seconds, and starts a partition without a stored offset, or with an offset Kafka no longer holds, at its earliest record. It stores the offsets after it handled a batch, so a restart can hand the last records again, and the step table keeps their first copy. While PostgreSQL does not answer, it hands the same record again, after half a second and then twice as long each time up to 30 seconds, and the records behind it on that partition wait, so no step is lost or reordered. A partition whose reading stopped because a handler panicked starts again at its stored offset within 5 seconds. Each record is handled in a span whose parent is the `traceparent` header of the producer, so a trace runs from the request to the step. A service that reads a topic with it serves `kafka_consumer_records_handled_total`, the records it handled, and `kafka_consumer_records_behind`, the records between the one it handles next and the end of the partition as of its last fetch, both with the labels `group`, `topic` and `partition`. A service that writes to a topic serves `kafka_producer_records_sent_total` with the label `topic`. money-service and money-query-service serve them for `jaypay.wallet.recharged`.

Every hour, starting when it starts, it deletes each flow, with its steps, whose newest step is older than 30 days.

### Logs, traces and metrics

The service logs, traces and serves `http_server_requests_seconds` the way money-aggregation-service does, and the pool metrics the way remittance-service does. It serves the consumer metrics below, which the Kafka panels of the dashboard Service overview read.

### Endpoints

- `GET /flows` returns the 50 newest flows by start time, each with its status, member id, amount, start and last time, last step, failed step and step count. `?flowType=RECHARGE`, `REMITTANCE`, `PAYMENT` or `SETTLEMENT` keeps one type, and any other type answers 400 `INVALID_FLOW_TYPE`. `?status=IN_PROGRESS`, `SUCCEEDED` or `FAILED` keeps one status, and any other status answers 400 `INVALID_STATUS`. The two filters combine, and the type is checked first.
- `GET /flows/{flowType}/{flowId}` returns one flow with its steps in the order of its flow type, or 404 `FLOW_NOT_FOUND`.

The admin console reaches both through `/api/event-flow/` for every staff role.

[docs/api-contract.md](api-contract.md) lists every endpoint of every service.

The tests in `backend/services/event-flow-service/tests` run against PostgreSQL and Kafka in containers started by Testcontainers. `java_parity.rs` sends the same records to the Java image of 0.9.0 and to the Rust service on two databases and checks that both answer every flow, list and refusal byte for byte the same, then lets the Rust service take over the Java database and the Java image start again on both databases. The Java image runs there without the migration that drops what only the Java version read, because it does not start on a database without those tables, and a test that applies every migration checks that they are gone.

### Known limitations

- `POST /money/increase` and the settlement an admin finishes by hand with `POST /payment/finish-settlement` publish no steps.
- A request that is refused and then sent again under the same request id keeps the first, failed copy of its first step.
- A flow whose records were lost while Kafka was down shows fewer steps or stays in progress.
- A settlement waiting for a merchant account sends its first step again on every run until the account appears. The service keeps the first copy, so the flow shows when the wait began.
- Every instance reads every partition, because the offsets are not in a Kafka consumer group, so more than one replica does the same work twice. The step table keeps it correct.
- The first start on a database of the Java version reads the whole topic again, because the Java version kept its offsets in Kafka. Each step it already holds stays as it was.
- The retention period is a constant in `backend/services/event-flow-service/src/lib.rs`, so changing it takes a new image. The Java version read it from `FLOW_RETENTION_PERIOD`.
- A record is read only in the shape the producers write: an amount that is a string or a fraction, or a time that is a number, makes it skipped.
- `GET /flows/{flowType}/{flowId}` with an encoded `/` in the id answers 404 `FLOW_NOT_FOUND`. The Java version answered the error page of Tomcat with 400.

## frontend-web

The customer site, a React app that nginx serves as static files. The browser reaches it and the services through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The session in the browser's `localStorage` under `jaypay.session` |
| Configuration | none |

### What it does

`frontend/site.conf.template`, which the three sites share, serves the single-page app, with the icon of each site at `/favicon.svg` from `apps/<site>/public`, and answers 404 under `/api/`, which is what a request gets when the gateway has no route for its method and path, internal endpoints, health and metrics included. The routes are `customerSite.routes` of the gateway. `src/api/gateway-routes.test.ts` runs every API call of the screens and fails when one has no route, when more than one route matches it, or when a route is not used.

The site has these pages:

- `/sign-up` signs a member up with a password and then offers to sign in. It offers no corporate account.
- `/sign-in` has the button that sends the visitor to the sign-in page of Keycloak, realm `customer`, with the Authorization Code flow and PKCE. `/callback` trades the code for tokens, and `/signed-out` is where Keycloak returns after a sign-out.
- `/` shows the wallet balance and tops it up through `POST /money/increase-eda`, the saga that withdraws from the linked bank account. It then reads `GET /money/top-ups/{id}` every second until the top-up has left `PENDING`, and says whether the bank sent the money. A member without a linked bank account is told to link one. It keeps the request id of a top-up that got no answer and sends it again when the member retries the same amount, so a retry never charges twice.
- `/history` lists the top-ups, the remittances sent and received and the payments of the member, newest first, the newest 50 of them, each with its amount, time and outcome. It reads `GET /money/top-ups/{id}`, `GET /remittance/{id}` and `GET /payment/history/{id}`, and names the other members through `GET /memberships/{id}/name`. A list that does not answer shows an error, and the others are still listed.
- `/account` shows or registers the bank account.
- `/send` sends money to a member or to a bank account. It offers the last five members the member sent to as buttons, and shows the name of a typed member id before the money goes. The send button waits until the name is confirmed, and an unknown id or the member's own id says so.
- `/pay` pays a merchant picked from `GET /memberships/merchants`, which lists the corporate members other than the member itself. When there is none, the page says so and shows no form.

The sign-in code is `frontend/packages/api/src/oidc.ts`, which the admin console uses too. The tokens live in memory only. The site reads the member id from the claim `membership_id` of the access token, sends the token with every `/api` request, and refreshes the tokens 30 seconds before the access token expires. After a reload a member who was signed in goes through Keycloak again without a click, and Keycloak's session cookie signs the tab in without the form while the session lasts. A failed refresh or a 401 ends the session in the tab and shows the sign-in button.

### Known limitations

- A customer cannot reset a forgotten password or change the email address of the account, and the email address is not verified.
- `/history` does not show what a merchant received or what settlement paid out, and does not tell a direct top-up from a saga top-up. A member who is no longer valid is named `member <id>`.

## frontend-admin

The admin console, a React app that nginx serves as static files. The browser reaches it, Keycloak and the services through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The staff tokens in memory only. The state, PKCE verifier and return path of a sign-in in progress in the tab's `sessionStorage` under `jaypay.admin.sign-in` |
| Configuration | none |

### What it does

`frontend/site.conf.template` serves the app and answers 404 to `/api/` and `/realms/`, which is what a request gets when the gateway has no route for its path and method, including the old `/api/auth/staff/` sign-in.

The menu is Members, Event flow, Settlement, Reviews, Regional money and My account, and each page opens with a line that says what it shows. The three lists share the pager of `src/Pager.tsx`, and a page number past the last one says where the list ends and links to its last page. A member id on the event flow timeline, on the settlement list and in a member's history links to that member's page, and each request in a member's history links to its flow. `src/api/gateway-routes.test.ts` runs every API call of the screens and fails when one has no route in `adminConsole.routes` of the gateway, when more than one route matches it, when a route is not used other than the two payout stop routes, which have no screen until [#315](https://github.com/chrysaor/JayPay/issues/315), or when a route other than the member edit, the merchant change and the payout stop lift needs more than the viewer role.

The console has these pages:

- `/callback` finishes a Keycloak sign-in. It refuses a `state` that this tab did not start, trades the code and the PKCE verifier for tokens, and opens the page the visitor asked for.
- `/signed-out` is where Keycloak returns after sign-out.
- `/members` lists the members from `GET /memberships`, newest first, 20 to a page, with the id, the name, personal or corporate, and active or inactive. The search field takes a name or a member id, and the search and the page stay in the address. A click on a row opens the member.
- `/members/:membershipId` shows the profile, which an operator or admin may edit, the wallet balance from `POST /money/member-money`, the bank account from `GET /banking/account/{id}`, for a corporate member the merchant record from `GET /merchants/{id}`, whose fee rate and status an operator or admin may change, and the history: the top-ups, the remittances sent and received and the payments from `GET /money/top-ups/{id}`, `GET /remittance/{id}` and `GET /payment/history/{id}`, the newest 50 of them, newest first, each with its time, amount, status, the other member and its request id. A list that does not answer shows an error, and the others are still listed. Every staff role sees all of it, and only the profile edit and the merchant form change data.
- `/money` shows the sum of balances at an address from money-aggregation-service and the total from money-query-service.
- `/event-flow` lists the 50 newest flows, newest first, filtered by type and status, with a column that names each type, 20 to a page, and refreshes the list every 5 seconds. The search field takes a part of a flow id or a whole member id. The console searches and pages the rows that `GET /flows` returned, so a flow older than those 50 is not found. The search and the page stay in the address beside the filters and the chosen flow, a change of a filter or of the search opens the first page, and a refresh keeps the page that is open. Selecting a flow shows its steps in order with the service, the outcome, the time since the previous step and the reason of a failure. The timeline refreshes every 2 seconds while the flow is in progress and stops once it succeeded or failed. On a screen narrower than 1500 pixels the timeline shows above the list. Members appear by id only. Every staff role may open it.
- `/settlement` lists the payments awaiting payout from `GET /payment/normal-status` with their fee and payout, 20 to a page, under the count, the total and the payout of the whole queue. The search field takes a payment id, a member id or a merchant id, and the console searches and pages the rows the service returned. The search and the page stay in the address. No staff role changes a payment here.
- `/reviews` lists the top-ups that need review from `GET /money/reviews` with their member, amount, the time they started waiting, how often the bank was asked and what it last answered. An operator or admin picks a reason code, types a reason and, when there is one, a reference in the row and then asks the bank again, resolves the top-up as refunded or resolves it as charged, and the page says what happened. The buttons stay off until the reason is typed. A viewer sees the list without the actions. Below it the page lists the remittances the sweep gave up on from `GET /remittance/reviews` with their sender, amount, state and the call they wait for. An operator or admin picks a reason code, types a reason and, when there is one, a reference, and then tries the remittance again or refunds the sender. The refund stays off for a remittance whose debit is not confirmed. Below that it lists the payments the sweep gave up on from `GET /payment/reviews`, which an operator or admin tries again the same way.
- `/account` shows the username and role and links to the Keycloak account console at `/realms/staff/account`, where staff change their password and set up an authenticator app.

Staff accounts are managed in the Keycloak admin console, which replaced the staff accounts page. [infra/docker/README.md](../infra/docker/README.md#staff-accounts) describes how to open it.

## frontend-partner

A test site of a partner company, a React app that nginx serves as static files. It shows that a JayPay account signs a member in on another site, over OpenID Connect and over SAML. The browser reaches it and the partner realm of Keycloak through the [gateway](#gateway).

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | `gateway` |
| Kafka | none |
| Other stores | The tokens in memory only. The state, PKCE verifier and return path of a sign-in in progress in the tab's `sessionStorage` under `jaypay.partner.sign-in.oidc` and `jaypay.partner.sign-in.saml` |
| Configuration | none |

### What it does

The site calls no JayPay service. It signs the visitor in and shows the claims of the ID token it received: the member id, the name and the email address.

- OIDC: the site sends the browser to the realm `customer` on the customer site, `http://localhost:8090`, as the public client `jaypay-partner-site` with PKCE, and trades the code at `/callback/oidc`.
- SAML: the site sends the browser to the realm `partner` on its own origin as the public client `partner-site`. That realm holds no passwords. Its identity provider `jaypay` sends a SAML request to the realm `customer`, checks the signature of the answer against the keys the realm `customer` publishes, links the partner account to the persistent name id of the assertion, which the realm `customer` keeps on the member as the attribute `saml.persistent.name.id.for.<partner realm>`, creates or updates that account from the name, the email address and the member id, with the email address as its username, and the site trades the code at `/callback/saml`.
- `/signed-out` is where Keycloak returns after sign-out.

## gateway

Envoy Gateway, the one entry of the three sites. It holds the route tables, checks the customer token on the customer API, checks the staff token and the role each route of the admin console needs, limits the request rate of the customer API in the cluster, and forwards. Decision [0040](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0040-gateway-api-with-envoy-gateway.md).

| | |
| --- | --- |
| Host port | `8090`, `8091`, `8094` |
| Memory limit | `384m` |
| Database | none |
| Calls | `frontend-web`, `frontend-admin`, `frontend-partner`, `membership-service`, `banking-service`, `money-service`, `remittance-service`, `payment-service`, `money-aggregation-service`, `money-query-service`, `event-flow-service`, and Keycloak |
| Called by | the browser, and in the cluster Prometheus, which scrapes the rate limit counters of every proxy on port 19001 |
| Kafka | none |
| Other stores | Its own certificates in the volume `gateway-state`, written by `gateway-certificates` before it starts |
| Configuration | `infra/docker/gateway/envoy-gateway.yaml` and the resources in `infra/docker/gateway/config/gateway.yaml`, both copied into the image `jaypay/gateway` |

### What it does

The routes, the rate limits, the staff realm and the roles are values of the chart `deploy/charts/gateway`. `make gateway-config` renders them into `infra/docker/gateway/config/gateway.yaml` for Compose, where Envoy Gateway runs in its standalone mode and reads that file, and Argo CD applies the same chart to the cluster. `make verify` fails when the file and the chart differ. In Compose the gateway starts only after `keycloak-config` applied the realm files to Keycloak and exited, so it never checks a token against a realm that lacks a setting of its file.

On the listener `web`, port 8090:

- A method and path of the table below go to the service, without the `/api/<service>` prefix. A member id is digits only.
- Before it routes a request, the gateway removes a header `X-JayPay-Member-Id` that the client sent and sets `X-JayPay-Customer-Site`, on every request of this listener. The client can neither send the member id nor drop the mark.
- Every route of the table except the sign-up needs an access token of the realm `customer` for the client `jaypay-customer-site`, signed with a key of the realm. The gateway answers 401 `UNAUTHENTICATED` without one and refuses an ID token. It writes the claim `membership_id` of the token into the header `X-JayPay-Member-Id`. A service answers 403 `NOT_YOUR_MEMBERSHIP` to a request with `X-JayPay-Customer-Site` that names another member or carries no member id, so a token without the claim opens nothing. Decisions [0044](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0044-customers-sign-in-through-keycloak.md) and [0045](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0045-customer-requests-marked-by-the-gateway.md).
- `/realms/customer/` and `/resources/` go to Keycloak, which serves the sign-in page, the tokens and the theme. The master and the staff realm have no route on this listener. The client `admin-cli` of the realm gives no token for a password.
- Everything else goes to frontend-web.
- In the cluster, one client address may send 300 requests a minute to these routes together, and 30 a minute to the route marked sign-in, which is the sign-up, with or without a query string. The Keycloak route counts 300 a minute of its own. The gateway answers 429 above a limit. The counts live in Valkey, so the limit holds across proxies. A request passes uncounted when the rate limit service or Valkey does not answer, and Prometheus then raises the alert `GatewayRateLimitFailedOpen` until 10 minutes after the last such request. The Compose stack has no rate limit. Decisions [0042](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0042-rate-limits-of-the-customer-api.md) and [0053](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0053-rate-limit-fails-open-in-sight.md).

| Method and path | Limit |
| --- | --- |
| `POST /api/membership/memberships`, without a token | sign-in |
| `GET /api/membership/memberships/{id}` | |
| `GET /api/membership/memberships/{id}/name` | |
| `GET /api/membership/memberships/merchants` | |
| `GET /api/banking/banking/account/{id}` | |
| `POST /api/banking/banking/account/register` | |
| `POST /api/money/money/member-money` | |
| `POST /api/money/money/increase-eda` | |
| `GET /api/money/money/top-ups/{id}` | |
| `POST /api/remittance/remittance/request` | |
| `GET /api/remittance/remittance/{id}` | |
| `POST /api/payment/payment/request` | |
| `GET /api/payment/payment/history/{id}` | |

On the listener `admin`, port 8091:

- `/realms/staff/` and `/resources/` go to Keycloak, so the browser signs in on the origin of the console.
- A method and path of the table below go to the service, without the `/api/<service>` prefix, when the request carries a staff token with the role. A valid token is signed by a key of the realm, has the issuer `http://localhost:8091/realms/staff` and the audience `jaypay-admin-console`, and has not expired. The gateway fetches the keys from Keycloak.
- Without a valid token the answer is 401 `UNAUTHENTICATED`, and with a token that lacks the role or names another audience 403 `FORBIDDEN`, both as JSON.
- This listener sets no `X-JayPay-Customer-Site`, so the services answer staff as they answer each other, for any member.
- Before it routes a request, the gateway removes a header `X-JayPay-Staff` that the client sent, and on a route of the table it writes the claim `preferred_username` of the staff token into `X-JayPay-Staff`, so a service learns who acts and the client cannot name someone else. Only the payout stop lift reads it.
- Everything else goes to frontend-admin.

| Method and path | Role |
| --- | --- |
| `GET /api/membership/memberships` | viewer |
| `GET /api/membership/memberships/{id}` | viewer |
| `PUT /api/membership/memberships/{id}` | operator |
| `GET /api/banking/banking/account/{id}` | viewer |
| `POST /api/money/money/member-money` | viewer |
| `GET /api/money/money/top-ups/{id}` | viewer |
| `GET /api/remittance/remittance/{id}` | viewer |
| `GET /api/payment/payment/history/{id}` | viewer |
| `POST /api/money-aggregation/money/aggregation/get-money-sum-by-address` | viewer |
| `GET /api/money-query/money/query/get-money-sum-by-address/{address}` | viewer |
| `GET /api/payment/payment/normal-status` | viewer |
| `GET /api/payment/merchants/{id}` | viewer |
| `PUT /api/payment/merchants/{id}` | operator |
| `GET /api/payment/settlement/payout-stop` | viewer |
| `POST /api/payment/settlement/payout-stop/lift` | admin |
| `GET /api/event-flow/flows` | viewer |
| `GET /api/event-flow/flows/{type}/{id}` | viewer |

The realm roles `viewer`, `operator` and `admin` in `realm_access.roles` are the roles. A route for viewer admits all three, a route for operator admits operator and admin, and a route for admin admits only admin. A disabled account or a removed role stops new sign-ins and refreshes at once, and an access token issued before keeps working until it expires, at most 3 minutes later.

The image `jaypay/gateway` is the Envoy Gateway image with the Envoy binary of the matching release copied in, because the standalone mode would otherwise download Envoy when it starts.

On the listener `partner`, port 8094:

- `/realms/partner/` and `/resources/` go to Keycloak, so the SAML sign-in runs on the origin of the partner site.
- Everything else goes to frontend-partner.
- No JayPay service is reachable, and the gateway checks no token here.

## traffic-generator

Keeps three members of its own topping up, sending money and paying, so that a stack nobody uses still fills its dashboards, logs, traces and the event flow of the admin console. It runs in Compose and in the environments local and dev, not in prod.

| | |
| --- | --- |
| Host port | none |
| Memory limit | `64m` |
| Database | none |
| Calls | none |
| Called by | none |
| Kafka | none |
| Other stores | none |
| Configuration | `TRAFFIC_INTERVAL_SECONDS`, `TRAFFIC_CUSTOMER_SITE_ADDRESS`, `TRAFFIC_ADMIN_CONSOLE_ADDRESS`, `CUSTOMER_SITE_URL`, `ADMIN_CONSOLE_URL`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_RESOURCE_ATTRIBUTES`, `RUST_LOG`. Secrets: `TRAFFIC_CUSTOMER_PASSWORD` from `SEED_CUSTOMER_PASSWORD`, `STAFF_OPERATOR_USERNAME`, `STAFF_OPERATOR_PASSWORD`. |

traffic-generator calls no service. It goes through the gateway like a browser: it signs in at Keycloak with the authorization code flow of the customer site and sends the requests of the screens with that token. It posts an account and its password only to the sign-in form of the realm it signs in to, at the gateway it is configured with, and a page whose form names any other address ends the sign-in. The code is in `backend/services/traffic-generator`. It serves nothing on port 8080, and its management port answers the health checks and the metrics of the shared crate.

### What it does

At the start it signs up the members `traffic-first@example.com`, `traffic-second@example.com` and `traffic-shop@example.com` with the address `Traffic`, links a bank account to the two customers, and signs in as the staff operator to make the shop corporate, because a member cannot do that itself. A member that exists is kept.

Then it makes one request every `TRAFFIC_INTERVAL_SECONDS`, 10 in every environment, in a round of six: the first customer sends 3,000 to the second, the second pays 4,500 at the shop, the second sends 3,000 back, the first pays, the first sends one more than its wallet holds, which remittance-service refuses, and the first pays again. A customer whose wallet holds less than the step needs tops up 50,000 through the saga first, and the step waits for the next turn. At 10 seconds that is about 8,600 requests a day.

### Changing the rate, and turning it off

`TRAFFIC_INTERVAL_SECONDS` takes 0.1 to 86400. Change it in `deploy/envs/<env>/service/traffic-generator.yaml`, or in `infra/docker/compose.yaml` for Compose, and no new image is needed. All its requests come from one address, so they count against the limits of the customer site together: 300 requests a minute. Each request also reads two balances, so an interval under one second meets that limit.

`replicas: 0` in the file of an environment stops it, and deleting the file removes it. `docker compose stop traffic-generator` stops it in Compose.

### When the gateway does not answer

After a request that gets no answer, a 5xx, a 401 or a 429, it waits twice as long before each next attempt, up to 300 seconds, and starts with the sign-up again, so it finds its members again after the data of a stack was removed. The first answer brings the interval back. It logs every request with its outcome and every failure with the wait.

