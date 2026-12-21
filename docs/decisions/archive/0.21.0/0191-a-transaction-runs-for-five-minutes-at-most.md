# 0191. A transaction runs for five minutes at most

## Release

0.21.0

## Status

accepted

## Context

Every connection of a pool limits a statement to `DATABASE_STATEMENT_MS`, a transaction idle between statements to `DATABASE_IDLE_TRANSACTION_MS` and the wait for a lock to `DATABASE_LOCK_WAIT_MS`, decisions [0100](../0.15.0/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) and [0123](../0.17.0/0123-a-statement-runs-for-ten-seconds-at-most.md). A transaction that sends short statements one after the other passes all three and stays open as long as its caller goes on. While it is open PostgreSQL removes no dead row younger than it, and the checkpoint of the bank balance cannot move past it, [#679](https://github.com/chrysaor/jaypay-rs/issues/679). Step G of the design of #679 adds `transaction_timeout`, which PostgreSQL has from version 17, to the pools. Compose runs PostgreSQL 18 and the Aurora of `infra/terraform` 18.4.

PostgreSQL turns the setting off unless set and gives no value to use. GitLab set 30 minutes on its production clusters after an incident, turned it off for its maintenance paths, and advises setting it per role or connection rather than for the whole cluster. The setting has to be longer than the limits of a statement and of an idle transaction, or those stop meaning anything.

## Options

1. 2 to 3 minutes.
2. 5 minutes.
3. 30 minutes, as GitLab.

## Decision

- Option 2, the recommendation the owner accepted. `DATABASE_TRANSACTION_MS`, 300000 unless set, is the `transaction_timeout` of every connection of the pool, set when the connection starts as the other limits are. The longest transaction a service runs on purpose is the verification of the sums of the bank balance, which waits for the lock of the comparison for up to 60 seconds and verifies for up to 60 more. Five minutes is about two and a half times that, and shorter than the 60 seconds held for 5 minutes after which `DatabaseTransactionOpenLong` fires, so a transaction of a pool ends before that alert.
- A service refuses to start when `DATABASE_TRANSACTION_MS` is not longer than `DATABASE_STATEMENT_MS` and `DATABASE_IDLE_TRANSACTION_MS`, because PostgreSQL would then end the whole session in their place.
- `database::noted` counts SQLSTATE `25P04` in `db_transaction_timeouts_total`, and `DatabaseTransactionTimedOut` fires when a service counted one in the last 10 minutes.
- The migrations at the start set `transaction_timeout = 0` where they already set `statement_timeout = 0`, in `Database::migrate` and in the migrations of money-service. When the migrations move out of the services, [#679](https://github.com/chrysaor/jaypay-rs/issues/679) step E, those lines go with them and the job of the migrations sets its own limit.
- A prepared transaction is not bound to a session, so the limit does not end it.

## What we gave up

- PostgreSQL ends the session, not only the transaction, so the pool drops the connection and opens a new one.
- A transaction of short statements can still stay open for 5 minutes.
- The value is not measured under load. A job that needs longer shows on `db_transaction_timeouts_total`.
- A connection outside the pools, such as `psql` of a person or a backup, is not limited.

## When to decide again

- When `db_transaction_timeouts_total` counts a transaction a service runs on purpose.
- When the migrations move out of the services.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- `backend/libs/common/src/database.rs`, `backend/libs/common/tests/database_time_limits.rs`
- `infra/docker/prometheus/alerts.yml`, `docs/alerts.md`
- [GitLab: transaction_timeout on maintenance paths](https://gitlab.com/gitlab-org/gitlab/-/merge_requests/255252)
