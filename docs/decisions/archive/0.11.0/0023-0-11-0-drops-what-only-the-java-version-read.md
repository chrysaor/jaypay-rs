# 0023. 0.11.0 drops what only the Java version read

## Release

0.11.0

## Status

accepted

## Context

Decisions [0005](../0.10.0/0005-postgres-through-sqlx-with-migrations-applied-at-start.md), [0007](../0.10.0/0007-payment-service-leaves-a-flyway-baseline-at-version-4.md) and [0011](../0.10.0/0011-money-service-leaves-a-flyway-baseline-at-version-3.md) keep the Axon tables and the Flyway history in every schema "while Java can still run on it". Decision [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) moved the stack to the Rust images, and 0.10.0 is the first release that runs only them. No Rust service reads those tables.

A schema change only goes forward and the previous release must run on the schema a release leaves, so the drop could not go into 0.10.0, whose previous release was Java 0.9.0. [#67](https://github.com/chrysaor/jaypay-rs/issues/67) asked in which release it goes.

## Options

- Keep the tables and the history.
- Drop them in 0.11.0.
- Drop them in a later release.

## Decision

The owner decided on 2026-12-02: 0.11.0 drops the tables and histories that only Java 0.9.0 reads. The previous release is the Rust 0.10.0, which does not read them.

- A new migration in each of the seven services with a database drops `association_value_entry`, `dead_letter_entry`, `domain_event_entry`, `saga_entry`, `snapshot_event_entry` and `token_entry`, the sequences `association_value_entry_seq` and `domain_event_entry_seq`, and `flyway_schema_history` where it exists.
- The first migration of each service stays as released, so a database of Java 0.9.0 or 0.7.0 is still taken over: it gets the tables with `if not exists` and the later migration drops them.
- The sequences `membership_seq` and `registered_bank_account_seq` stay, because membership-service and banking-service take their ids from them.
- The tests that run the Java 0.9.0 image beside a Rust service on one database leave the new migration out, because the Java image does not start without those tables. They still show that both answer the same. A test of each service applies every migration to a database a Java version left and checks that the tables are gone and the rows of the service are kept.
- The tests whose only point was that the Java image starts on a database Rust migrated are removed: money-query-service had one.

## What we gave up

- The Java version 0.9.0 no longer starts on a database that 0.11.0 migrated. A failed 0.11.0 is answered with 0.10.0.
- The events and sagas the Java version left in the Axon tables are deleted. No Rust service read them.
- The tests beside the Java image run on the schema of 0.10.0, not on the newest one.

## When to decide again

When a table of a later release needs the Java image for a comparison on the newest schema, or when the Java image is no longer kept.

## Links

- Issue [#67](https://github.com/chrysaor/jaypay-rs/issues/67)
- Decision [0005](../0.10.0/0005-postgres-through-sqlx-with-migrations-applied-at-start.md)
- Decision [0007](../0.10.0/0007-payment-service-leaves-a-flyway-baseline-at-version-4.md)
- Decision [0011](../0.10.0/0011-money-service-leaves-a-flyway-baseline-at-version-3.md)
- Decision [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md)
