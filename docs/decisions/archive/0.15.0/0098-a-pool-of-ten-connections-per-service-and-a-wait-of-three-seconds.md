# 0098. A pool of ten connections per service, and a wait of three seconds for one

## Release

0.15.0

## Status

accepted. [0127](../0.17.0/0127-a-request-that-got-no-connection-from-a-database-that-does-not-answer-is-told-to-come-again.md) changes the answer of a request that got no connection while the pool was not full, from 500 to 503 `DATABASE_UNAVAILABLE`.

## Context

Every service opened a pool of 3 connections to PostgreSQL, `POOL_SIZE` in `backend/libs/common/src/database.rs`. The number came from decision 0033 of the Java version, which cut the pool so that nine services fit into a postgres container of 256 MiB. It was never sized for the work of a service.

- Three requests used the database at a time. The fourth waited for a connection for the 30 seconds that sqlx waits by default, longer than the 10 seconds a calling service waits.
- The workers of a service share the pool with its requests. money-service runs nine.
- A request that got no connection ended as 500, like any failure of the database, and nothing counted it.
- `make traffic` sends one scenario a second, so nothing showed it.

sqlx, CloudNativePG and the pooler of EDB default to 10, PgBouncer to 20, and the pool sizing page of HikariCP gives `(cores * 2) + spindles`, 10 for its example of four cores, and warns that a larger pool lowers throughput. [#349](https://github.com/chrysaor/jaypay-rs/issues/349) asks for 10 per service as a setting, a limit on the wait, an answer of its own, the series and the alert.

## Options

For the answer to a request that got no connection:

- Each of the about 70 places that turn a store failure into 500 looks at the failure. The services erase the failure in their store before the web layer sees it, so each port and each handler would carry the reason.
- The store notes the failure where it erases it, and the layer that every request passes turns the 500 of such a request into the answer. One function in each store, and no handler changes.

## Decision

- `DATABASE_POOL_SIZE` sets the pool of a service, 10 unless set, and `DATABASE_POOL_WAIT_MS` the wait for a connection, 3000 unless set. Both are read once at the start, and no environment sets them yet.
- A request that got no connection in time while the pool was full is answered with 503, `{"error": "DATABASE_BUSY"}` and `Retry-After: 1`. The function `failed` of each store, the approval book and the Kafka consumer call `database::noted` with the failure, which counts it and marks the request, and the request layer of `libs/common` replaces a 5xx answer of a marked request. sqlx gives the same failure, `PoolTimedOut`, when PostgreSQL does not answer, so the request is marked only when every connection of the pool is open and none is idle at that moment, and a request that fails because the database is down stays a 500. A test fails when a store has a `failed` that does not call it.
- `db_pool_wait_seconds` is a histogram of the wait, `db_pool_timeouts_total` counts the callers that got no connection, for either reason, and `db_pool_connections_max` shows the setting. The alert `DatabasePoolFull` fires when every connection of a pool is in use for 2 minutes, and `DatabaseConnectionNotGiven` when a caller got none in the last 10 minutes.
- PostgreSQL runs with `max_connections=200` in Compose and in `local`, `dev` and `prod`. The issue names 150, which is exactly what seven services and Keycloak can hold while a rollout runs the old and the new pod of each service together, 7 x 2 x 10 + 10, and leaves none of the 3 connections that PostgreSQL keeps for a superuser. `scripts/database_connections.py`, run by `check-deploy`, adds up the pools of an environment and fails when they do not fit.
- This replaces decision 0033 of the Java version.

## What we gave up

- 10 is the usual starting value, not one measured here. The load checks of [#344](https://github.com/chrysaor/jaypay-rs/issues/344) show which service needs more.
- The histogram holds the callers that ask the pool for a connection or a transaction through `Database::acquire` and `Database::begin`. About 45 statements run straight on the pool and wait unmeasured. Their timeouts are counted and answered like the others.
- A request that did part of its work and then got no connection for the rest is told to try again, as it was told 500 before. The endpoints that move money take a request id and answer a repeated request with what the first one did.
- The durably workers take their connections from the same pool and report a timeout in their own way. It is not in `db_pool_timeouts_total`.
- The readiness check still takes a connection of the pool, so a pool that stays full takes the pod out of traffic. With one replica that leaves nobody to answer until a connection is free.
- 150 open connections take about 270 MiB of the 512 MiB of PostgreSQL. A pool opens a connection only when a caller needs it, so a stack at rest holds far fewer, and `make smoke` fails above 80% of the limit.
- The number of services and the pod a rollout adds are counted by the gate. A second replica of every service does not fit into 200 and fails the gate until the pools or `max_connections` change.

## When to decide again

When the load checks of #344 show the wait or the pool of a service, when a service runs more than one replica, or when the database is Aurora, whose `max_connections` follows the instance size.

## Links

- [#349](https://github.com/chrysaor/jaypay-rs/issues/349)
- Decision 0033 of the Java version, https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0033-three-postgres-connections-per-service.md
