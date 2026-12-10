# 0124. One sender carries sixteen steps of a top-up at once and writes them in one transaction

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

A top-up of money-service is four messages of its outbox, one for each step. Four senders each took one message, sent it and deleted it, which is two commits for a message. At 160 top-ups a second the database of money-service committed 13.1 times for each top-up, and at 320 a second the outbox grew and 9 top-ups a second completed, [#450](https://github.com/chrysaor/jaypay-rs/issues/450).

[#461](https://github.com/chrysaor/jaypay-rs/issues/461) names three ways to spend less on a message, and the owner chose the first two for now: more sends at once, and the deletes of several messages in one transaction. The third, a step of a saga that makes no row in the outbox, is decided after two instances are measured.

## Options

1. More senders, each as before.
2. One sender that sends several messages at once, deletes what it sent and takes the next messages in one transaction, `outlast` 0.3.0.
3. A message that is born claimed by the process that published it, so that no claim is written.

## Decision

- Option 2. money-service runs one sender for the steps of a top-up and one for the notices to Kafka, each with `concurrency` 16. The sender never sends two messages of one top-up at the same time, so the order of its steps is kept, and the order and the leases stay in the database, so a second instance takes what the first does not.
- The transaction that starts a top-up wakes the sender of its process after its commit. A sender of another instance finds the message at its next poll, 0.5 seconds at most.
- Option 3 was not built. A step publishes the message of the next step while the row of its own message is still in the outbox, so only the first of four messages would have been born at the head of its key.
- The sender of `outlast` 0.3.0 turns off the plans that read all of `outlast_outbox` for its own transactions. With the statistics of a table that PostgreSQL analyzed while it was empty, the claim read every row and sorted them for each message, see the retrospective of 2026-12-10.

## What we gave up

- 16 is not measured against other values. It is four times the four senders that followed 160 a second.
- A message that was sent stays in the outbox until the next transaction of the sender commits. A sender that dies in between sends it again after the lease, which the steps accept as they did.
- The plans are fixed by settings of the planner in the transaction of the sender. A release of PostgreSQL that plans the claim differently is not noticed by a test of the services, only by the test of the crate.
- 400 top-ups a second are not followed, and the cause is not known. A pool of 30 connections in place of 10 changed nothing.

## When to decide again

- When two instances are measured, for the third way of #461.
- When the number of sends at once is measured against the rate that is followed.

## Links

- [#461](https://github.com/chrysaor/jaypay-rs/issues/461), [#450](https://github.com/chrysaor/jaypay-rs/issues/450), [#449](https://github.com/chrysaor/jaypay-rs/issues/449)
- [outlast 0.3.0](https://github.com/chrysaor/outlast/pull/4)
- `backend/services/money-service/src/lib.rs`, `backend/services/money-service/src/adapter/persistence.rs`, `backend/services/money-service/tests/woken_steps.rs`
- [The outbox read all of its table for each message it took](../retrospectives/2026-12-10-the-outbox-read-all-of-its-table-for-each-message-it-took.md)
