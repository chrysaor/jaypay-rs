# 0100. A wait of one second for a lock, and ten for a transaction that stays idle

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

About thirty statements take a row lock, most of them wait for the row, and ten transactions wait for an advisory lock. No service set `lock_timeout` or `idle_in_transaction_session_timeout`, and no code named the SQLSTATE of a deadlock, `40P01`, or of a lock that was not given in time, `55P03`.

- A transaction that stopped while it held a row kept every later request for that row waiting with no limit, each with a connection of the pool.
- A deadlock ended as 500 like any failure of the database, and nothing counted it.

[#348](https://github.com/chrysaor/jaypay-rs/issues/348) asks for a limit on both, an answer of its own, a counter and an alert for each, a review of the order of the locks and a test per service, and names the values to start with: 1 second for a lock, the size of `deadlock_timeout`, and 10 seconds for an idle transaction, until the load checks of [#344](https://github.com/chrysaor/jaypay-rs/issues/344) measure how long a transaction holds a row.

## Decision

- `DATABASE_LOCK_WAIT_MS`, 1000 unless set, is the `lock_timeout` of every connection of the pool, and `DATABASE_IDLE_TRANSACTION_MS`, 10000 unless set, its `idle_in_transaction_session_timeout`. Both are startup options of the connection, so every statement of a service runs under them, the workers included. No environment sets them yet.
- `database::noted`, which every store already calls with its failure since decision 0098, counts `55P03` in `db_lock_timeouts_total` and `40P01` in `db_deadlocks_total` and marks the request. The request layer answers a 5xx of a marked request with 503, `{"error": "RECORD_BUSY"}` and `Retry-After: 1`. Both failures roll the transaction back, so the same request can be sent again.
- The alerts `DatabaseLockNotGiven` and `DatabaseDeadlock` fire when a service counted one in the last 10 minutes.
- The migrations at the start run on a connection without the limit on a lock, as before. A second pod that starts while the first migrates waits for the advisory lock of sqlx, and a limit of 1 second would end its start.
- The review of the order of the locks found no two transactions that take the same locks in opposite order, and no transaction that stays open over a call to another service or the bank. `docs/services.md` holds the order of each service.

## What we gave up

- The values are the ones the issue names, not measured ones. A limit that is too short shows on `db_lock_timeouts_total`.
- The histograms of the time a transaction stays open and of the wait for a lock, which the issue puts before the final values, are left to the load checks of #344.
- The workers get the same limit as the requests. A worker that got no lock fails its round and runs again at its next one.
- A session that PostgreSQL ended for staying idle in a transaction is not counted. Its next statement fails, and the store answers it as a failure of the database.
- The review read the statements that take a lock and the transactions around them. Nothing checks the order by itself, so a new transaction can break it, and `DatabaseDeadlock` is what shows it.
