# 0123. A statement runs for ten seconds at most, and the oldest transaction and the dead rows of the queues are measured

## Release

0.17.0

## Status

accepted

## Context

Nothing limited how long a statement of a service ran, and nothing reported a transaction that stayed open. While measuring for [#450](https://github.com/chrysaor/jaypay-rs/issues/450) a query of money-service ran for 22 minutes, went on after the service was started again, and kept PostgreSQL from removing the dead rows of `outlast_outbox`, which made the outbox 15 times slower. No alert fired and no metric showed it. Decision [0100](archive/0051-0100/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) limits the wait for a lock and a transaction that stays idle, not a statement that runs.

[#458](https://github.com/chrysaor/jaypay-rs/issues/458) asks for a time limit on the connections of each service, a longer one where a job needs it, a metric and an alert for the oldest open transaction and for the dead rows of the queue tables, and a line in the report of `make load`.

## Options

1. A limit on the role or the database in PostgreSQL, `ALTER ROLE ... SET statement_timeout`.
2. A limit as a startup option of every connection of the pool, as `lock_timeout` is set.
3. A limit in the service, a timeout around the call.

## Decision

- Option 2. `DATABASE_STATEMENT_MS`, 10000 unless set, is the `statement_timeout` of every connection of the pool. 10 seconds is the time a service waits for the answer of another service, so a statement that runs longer answers a caller that is gone. A limit in the service leaves the statement running in PostgreSQL, which is what happened, and a limit on the role is outside the code and its tests.
- `database::noted` counts SQLSTATE `57014` in `db_statement_timeouts_total`. The statement fails as any failure of the store does, and the alert `DatabaseStatementTimedOut` fires when a service counted one in the last 10 minutes.
- A job that needs longer sets its own limit in its transaction, as the comparison of the bank balance does with 30 seconds, decision [0121](0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md). The migrations at the start run without the limit.
- A service that starts from its environment reads, every 15 seconds, the age of the oldest transaction of its database from `pg_stat_activity` into `db_oldest_transaction_seconds`, and the dead rows of `outlast_outbox`, `outlast_deadline` and `outlast_inbox` from `pg_stat_user_tables` into `db_queue_dead_rows`.
- `DatabaseTransactionOpenLong` fires when the oldest transaction has been older than 60 seconds for 5 minutes, and `QueueTableDeadRows` when a queue table has held more than 100,000 dead rows for 10 minutes.
- `make load` names a database whose oldest transaction was open for 30 seconds during a step.

## What we gave up

- The values are not measured. Under 160 top-ups a second `outlast_outbox` reached 35,000 dead rows between two runs of autovacuum, and 130,000 behind the query of 22 minutes, which is where 100,000 comes from. A limit that is too short shows on `db_statement_timeouts_total`.
- A request whose statement was ended is answered as a failure of the store, not with an answer of its own.
- Every instance of a service measures the same database, so two instances report the same value twice. The alerts take the maximum.
- A role sees the start of the transactions of its own sessions in `pg_stat_activity`. A transaction of another role in the same database is not measured unless the role of the service may read all statistics.
- The measure takes a connection of the pool for two short statements every 15 seconds. With a pool that is full it waits like any caller and keeps the last value when it gets none.
- `SQLSTATE 57014` is also the answer to a statement a person cancelled, which is counted as well.

## When to decide again

- When `db_statement_timeouts_total` counts statements that have to run longer than a request.
- When a database is read by a role other than the one of its service.

## Links

- [#458](https://github.com/chrysaor/jaypay-rs/issues/458), [#450](https://github.com/chrysaor/jaypay-rs/issues/450), [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
- `backend/libs/common/src/database.rs`, `backend/libs/common/tests/database_time_limits.rs`
- `infra/docker/prometheus/alerts.yml`, `docs/alerts.md`
