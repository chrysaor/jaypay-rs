# 0271. wallet-service forgets every message it handled after 14 days

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

wallet-service keeps the id of each message it handled in `outlast_inbox`, so that a copy changes nothing. It keeps them under two consumers: `ledger-entries` for the facts of the ledger that Kafka brings, and `durably-saga:top-up` for the answers to the steps of a top-up. A top-up leaves about seven rows, most of them of the second kind.

Only the rows of `ledger-entries` were deleted, after 30 days. Nothing deleted the others. In [the measurement](../load.md#top-ups-on-a-ledger-of-300000-entries-measured-on-2026-12-27) the table held 2.7 million rows in 607 MB, and every insert into it waited for the disk.

How long a copy can come:

- A fact of the ledger comes from `jaypay.ledger.entries`, and the broker keeps a record 7 days.
- An answer to a step comes again when an instance sent the call and stopped before it committed the answer. The row of `outlast_outbox` is then sent again under the same id. The id is recorded in the transaction that handles the answer, and the row of the outbox goes right after it, so a copy follows once the lease of the step ran out, or when an instance runs again if all of them were down.
- A parked record that a person processes again can be of any age.

A copy that comes after its row is gone does not depend on the row. The row of `outlast_saga` is never deleted, and its stage takes a message only while it waits for that step. The ledger refuses a second credit by the request id at any age.

## Options

- Keep 30 days and delete both kinds. The table would hold twice the rows for no copy that can come.
- 14 days for both kinds.
- 8 days, just above the broker. It leaves one day when the retention of a topic is raised or the clock of a deletion is late.
- `forget_ended` of outlast, which deletes the rows of the saga too. The list and the history of the top-ups and the check against the ledger read `outlast_saga`.
- Identifiers in the order of time. It would make the inserts cheaper, but the ids come from outlast and from money-service, and the table would still grow for ever.
- Partitions by day. A change of the schema for a table that a delete by index keeps small enough.

## Decision

- The round `forget-handled-messages` of each instance deletes the rows of both consumers that are older than 14 days, `KEEP_HANDLED_MESSAGES`, every hour and 1,000 at a time. 14 days are twice what the broker keeps.
- `outlast_saga` is not deleted.
- `scripts/verify/kept_periods.py` also compares `KEEP_HANDLED_MESSAGES` with the retention of the brokers, so `make verify` fails when a broker keeps a record as long as wallet-service keeps its id.
- money-query-service keeps its 30 days, because the inbox is its only guard.

This replaces the 30 days of decision [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md) for wallet-service only.

## What we gave up

- After 14 days nobody can read from `outlast_inbox` when a message was handled. The top-up, its stage and the entry of the ledger stay.
- The first round after the upgrade deletes every older row of the steps, in statements of 1,000. How long that takes on a large table was not measured.
- PostgreSQL reuses the room of deleted rows and does not give it back to the disk.
- The name `durably-saga:top-up` is the one outlast stores and does not offer as a function. A test starts a top-up and fails when outlast stores its rows under another name.

## When to decide again

When a topic wallet-service reads is kept longer than a week, when the rows of `outlast_saga` are to be deleted, or when the rows of 14 days no longer fit in the memory of PostgreSQL.

## Links

- Issue [#457](https://github.com/chrysaor/jaypay-rs/issues/457)
- Decision [0107](archive/0.16.0/0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md)
