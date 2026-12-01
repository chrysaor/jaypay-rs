# 0011. money-service leaves a Flyway baseline at version 3 for the Java image

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

[#53](https://github.com/chrysaor/jaypay-rs/issues/53) moves the wallets and the ledger of money-service to Rust and asks that it take over the `money` database the Java image filled, the schema of 0.7.0 among them, and that the Java image still start on the database it leaves. The Java money-service has three Flyway migrations. `V1` is the schema of 0.7.0 with `if not exists`, `V2` creates `ledger_entry` and `ledger_line` without `if not exists` and writes an opening entry for each wallet with a balance, and `V3` opens the payables of the payouts recorded before the ledger. The Java image baselines a database without `flyway_schema_history` at version 1 (`baseline-on-migrate`, `baseline-version: 1` in `jaypay-common.yml` of 0.9.0) and then runs `V2`, which fails on the tables the Rust migration made, so without a history row the Java image does not start on a database that Rust made or that 0.7.0 left. Decision [0007](0007-payment-service-leaves-a-flyway-baseline-at-version-4.md) met the same problem in payment-service.

## Options

- Leave `flyway_schema_history` alone. The Java image does not start on a database Rust made.
- Write the three rows that Flyway writes for `V1` to `V3`, with their checksums. The Rust migration then depends on the bytes of the Java migrations.
- Write one `BASELINE` row at version 3 when the table holds no row, as decision 0007 does at version 4.

## Decision

The first migration of money-service is the Java 0.9.0 schema with `if not exists`. It creates the ledger tables and writes the opening entries of `V2` only when `ledger_entry` does not exist, so a database of 0.7.0 gets the ledger `V2` would have given it and a database of 0.9.0 keeps its own. It then creates `flyway_schema_history` with `if not exists` and inserts `(1, '3', '<< Flyway Baseline >>', 'BASELINE', ...)` only when the table holds no row. `V3` is not ported: on a database of 0.7.0 it finds no payout and writes nothing, and a database of 0.9.0 already ran it. `tests/java_schema.rs` starts the Java 0.9.0 image on a database Rust migrated, empty or from the schema of 0.7.0, and checks that it starts and answers like Rust, and `tests/persistence.rs` checks the row and the opening entries.

## What we gave up

- A database that a Java 0.8.x image left, with Flyway below version 3, keeps its rows. The Java 0.9.0 image then runs the later migrations on tables Rust may have created and may not start, and Rust does not open the payables of its payouts as `V3` would. No such database is known to run.
- The schema keeps a second migration history that only the Java image reads.

## When to decide again

When no Java image needs to run on the `money` database any more, a later migration may drop `flyway_schema_history`.

## Links

- Issue [#53](https://github.com/chrysaor/jaypay-rs/issues/53)
- Decision [0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md)
- Decision [0007](0007-payment-service-leaves-a-flyway-baseline-at-version-4.md)
