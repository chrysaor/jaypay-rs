# 0160. The public id columns come without an index until a read by public id needs one

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0144](0144-a-resource-seen-outside-gets-a-uuid-v7-public-id-and-keeps-its-bigint-key-inside.md) and step 2 of [#557](https://github.com/chrysaor/jaypay-rs/issues/557) add a nullable `public_id` with a unique index to `payment`, `refund` and `payout`. While [#666](https://github.com/chrysaor/jaypay-rs/issues/666) added a column to `payment` in the same release, two ways of building an index failed. Built in the migration of the column, the index reads the whole table while the transaction still holds the lock of the `ALTER TABLE`, so the previous release cannot read the table until it ends, which `backend/AGENTS.md` asks to avoid. Built with `CREATE INDEX CONCURRENTLY` in a migration without a transaction, it deadlocked in the test where several instances migrate at once: the build waits for the transaction of the instance that waits for the advisory lock of the migrator.

## Options

1. Add the columns now and the index later, when a request reads a row by its public id.
2. Build the index in the migration of the columns.
3. Build it concurrently in the migrator.

2 stops the reads of the previous release for as long as the table takes to read. 3 deadlocks when instances migrate at once.

## Decision

- Payment migration `0043` adds the three columns, nullable, with no default, no trigger and no index.
- payment-service makes each id with `Uuid::now_v7()` when it stores the row, so two rows share one only if two ids made in the same millisecond also share their random bits, and nothing in this step reads a row by it.
- The unique index comes with the first request that reads a row by its public id, built in a way that neither holds the lock of a large table while it reads it nor deadlocks with the migrator.

## What we gave up

- Until then the database does not refuse a second row with the same public id.

## When to decide again

When a request first reads a payment, a refund or a payout by its public id, or before `NOT NULL` in step 4 of #557.

## Links

- [#557](https://github.com/chrysaor/jaypay-rs/issues/557)
- [#666](https://github.com/chrysaor/jaypay-rs/issues/666)
