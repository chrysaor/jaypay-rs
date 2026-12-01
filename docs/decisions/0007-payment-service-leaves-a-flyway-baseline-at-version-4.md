# 0007. payment-service leaves a Flyway baseline at version 4 for the Java image

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

[#40](https://github.com/chrysaor/jaypay-rs/issues/40) moves payment-service to Rust and asks that it take over the `payment` database the Java image filled and that the Java image still start on the database it leaves. Decision [0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md) leaves `flyway_schema_history` as it is, and that is enough for remittance-service, whose Java migrations create their tables with `if not exists`. The Java payment-service has four Flyway migrations, and `V2` to `V4` create `merchant`, `payout`, `payout_payment` and `payout_stop` without `if not exists`. The Java image baselines a database without `flyway_schema_history` at version 1 (`baseline-on-migrate`, `baseline-version: 1` in `jaypay-common.yml` of 0.9.0) and then runs `V2`, which fails on the tables the Rust migration made, so the Java image does not start on a database that Rust made or that 0.7.0 left.

## Options

- Leave `flyway_schema_history` alone, as remittance-service does. The Java image does not start on a database Rust made.
- Write the four rows that Flyway writes for `V1` to `V4`, with their checksums. The Rust migration then depends on the bytes of the Java migrations.
- Write one `BASELINE` row at version 4 when the table is missing, the row Flyway itself writes for a baseline. Flyway then treats the schema as at `V4` and runs nothing.

## Decision

The first migration of payment-service, the Java 0.9.0 schema with `if not exists`, also creates `flyway_schema_history` with `if not exists` and inserts `(1, '4', '<< Flyway Baseline >>', 'BASELINE', ...)` only when the table holds no row. A database the Java image made keeps its own rows, and one that Rust made or that 0.7.0 left gets the baseline. `tests/java_schema.rs` starts the Java 0.9.0 image on a database Rust migrated and checks that it starts, reads the baseline and answers like Rust, and `tests/persistence.rs` checks the row on an empty database and on the 0.7.0 schema.

## What we gave up

- A database that a Java 0.8.x image left, with Flyway below version 4, keeps its rows. Rust creates the later tables, and the Java 0.9.0 image then runs `V2` or later on them and does not start. No such database is known to run.
- The schema keeps a second migration history that only the Java image reads.

## When to decide again

When no Java image needs to run on the `payment` database any more, a later migration may drop `flyway_schema_history`.

## Links

- Issue [#40](https://github.com/chrysaor/jaypay-rs/issues/40)
- Decision [0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md)
