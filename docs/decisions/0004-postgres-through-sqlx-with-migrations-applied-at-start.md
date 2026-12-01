# 0004. A Rust service reaches PostgreSQL through sqlx and applies its embedded migrations when it starts

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

remittance-service is the second service in Rust and the first that keeps data in PostgreSQL. [#10](https://github.com/chrysaor/jaypay-rs/issues/10) asks for the parts every later service with a database uses: database access with `sqlx` through its runtime functions, with no ORM and no compile-time query macros, the pool, readiness and metrics of a database in `backend/libs`, migrations kept in the repository, embedded in the binary and applied when the service starts, safe when several instances start at once, and the gate check that a released migration does not change, brought back for the Rust migrations. The service has to start on an empty database and on the database Java 0.9.0 left, and Java 0.9.0 has to run on the database the Rust service leaves, because a schema change only goes forward and the previous release must run on the schema a release leaves ([decision 0041 of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0041-schema-changes-only-go-forward.md)).

## Options

The issue names one design, and only that one was recorded.

## Decision

- `backend/libs/common/src/database.rs` opens a pool of three connections, the size the Java images use ([decision 0033 of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0033-three-postgres-connections-per-service.md)), from `DATABASE_URL` and the secret `DATABASE_PASSWORD`. `/actuator/health` answers 503 `DOWN` while PostgreSQL does not answer within 2 seconds, and the metrics carry the `hikaricp_connections_*` gauges that the dashboards read.
- A service writes its SQL as `&'static str` and runs it with `sqlx::query` and `sqlx::query_as`. Nothing is checked against a database at compile time, so the tests run every query against PostgreSQL in a container that Testcontainers starts, with the image that `compose.yaml` runs.
- The migrations live in `backend/services/<service>/migrations` as `<version>_<description>.sql`. `sqlx::migrate!` embeds them, and the service applies them before it opens its ports. sqlx holds a PostgreSQL advisory lock while it migrates and records each migration in `_sqlx_migrations`.
- remittance-service's first migration is the schema of the Java 0.9.0 migrations with `if not exists`, the Axon tables included, so it changes nothing in a database Java made. Flyway's `flyway_schema_history` stays as it is, and Java takes over a database Rust made at its baseline version 1. `tests/java_schema.rs` starts the Java 0.9.0 image against the same PostgreSQL in both directions.
- The `migrations` step of `make verify`, `scripts/check-migrations.py`, compares the migrations with those of the newest `vX.Y.Z` tag: a released one must not change or go, and a new one takes a higher number. Before the first release of this repository it checks only the names. In a shallow clone without tags it fails.

## What we gave up

- A query that does not match the schema fails in a test, not in the compiler.
- remittance-service takes `DATABASE_URL` and `DATABASE_PASSWORD` instead of the `SPRING_DATASOURCE_*` variables, so its entries in `compose.yaml` and `deploy/envs` changed with the image.
- The schema keeps the Axon tables and both migration histories while Java can still run on it.
- Until the first release there is no released migration to protect.

## When to decide again

When a later Rust service needs a schema change that the Java version could not run on, or when no Java image needs to run on a Rust database any more.

## Links

- Issue [#10](https://github.com/chrysaor/jaypay-rs/issues/10)
