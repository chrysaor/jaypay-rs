# 0022. Ended sagas and handled messages are kept 30 days

## Release

0.11.0

## Status

accepted

## Context

Decision [0012](../0.10.0/0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md) left one `durably_saga` row and one `durably_inbox` row for each answer of each top-up in money-service, and decision [0014](../0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) one `durably_inbox` row for each top-up in money-query-service. Nothing deleted them, see [#68](https://github.com/chrysaor/jaypay-rs/issues/68).

The inbox row is what makes a repeated message harmless, so it may go only when the message can no longer be repeated. Kafka keeps a record of `jaypay.wallet.recharged` for 7 days, its default, which no setting of the stack changes. The outbox of money-service sends a message until Kafka takes it, and a saga of a top-up ends at its deadline at the latest.

## Options

- Keep every row.
- Delete a row once it is older than an age, in the durably crates, called by each service.
- Partition the tables by time and drop partitions.

## Decision

- `durably_inbox::forget` deletes the messages a consumer received before an age, and `durably_saga::forget_ended` deletes the instances of a saga that ended before an age and the messages of its inbox older than it. An instance that has not ended is kept however old it is.
- Both delete the oldest rows first, at most as many as the caller names, and lock them with `FOR UPDATE SKIP LOCKED`, so several instances can run them at once and none waits for another.
- money-service and money-query-service keep the rows 30 days and delete what is older every hour, 1000 rows at a time until none is left. 30 days is more than four times what Kafka keeps, and a top-up ends within minutes.
- A new migration in each crate and each of the two services adds the index the deletion reads: `durably_inbox (consumer, received_at)` and `durably_saga (kind, ended_at)` for ended rows.
- The repeat of a top-up whose saga is deleted still answers its first result and charges nothing, because `wallet_change` keeps the request. A test of money-service holds this.

## What we gave up

- A message that is repeated after more than 30 days is handled a second time by money-query-service. Kafka no longer holds a record that old.
- The age, the pace and the batch are constants of the two services, not settings.
- The first run after an upgrade deletes every row older than 30 days in batches of 1000, each in its own statement.

## When to decide again

When the topic keeps records longer than the rows are kept, when a saga can run for days, or when the tables are large enough that deleting row by row costs too much.

## Links

- Issue [#68](https://github.com/chrysaor/jaypay-rs/issues/68)
- Decision [0012](../0.10.0/0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md)
- Decision [0014](../0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md)
