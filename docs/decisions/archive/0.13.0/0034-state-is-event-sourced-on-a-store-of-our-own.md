# 0034. State is event sourced, on an event store of our own in PostgreSQL

## Release

0.13.0

## Status

accepted

## Context

The Java version kept its wallets and its sagas as events in Axon Server. The plan of the rewrite was to keep event sourcing, sagas and deadlines and to put them on PostgreSQL, with an existing Rust library first and code of our own only when none fits. The Rust version up to 0.12.0 has the sagas, the deadlines, the outbox and the inbox as the durably crates, and stores the current state of a wallet, a payment or a transfer in a row. No record decided to leave event sourcing out. The owner asked why it was missing, and decided on 2026-12-04 to implement it.

The owner also judged the outbox of 0.12.0: its dispatchers share the work by locking rows, which is close to locking rows in the application. An event log read by position is the answer to that as well, and [#159](https://github.com/chrysaor/jaypay-rs/issues/159) builds the reader.

Four crates were read at the source on 2026-12-04, at the heads of their default branches:

| Crate | What stood in the way |
| --- | --- |
| `cqrs-es` 0.5.0 with `postgres-es` 0.5.0 | `persist` begins a transaction on its own pool, so the events cannot commit with a saga step or a row of the service. The aggregate trait takes the command handling and the services with it. |
| `esrs` 0.19.1 | `persist` begins a transaction on its own pool too, and the time of an event is the clock of the process. A stream is an aggregate id of type `Uuid`. |
| `eventastic` 0.5.0 with `eventastic_postgres` | It accepts a transaction of the caller, `transaction_from`. It brings its own outbox and its own side effect model, next to the outbox and the saga of durably, and takes the time from the process. |
| `disintegrate` 4.0.0 with `disintegrate-postgres` 4.0.1 | Its model has no stream of one thing: a decision reads events by a query over tags. The append sets the transaction to `SERIALIZABLE`. Its read of all events stops at the oldest append that is still open, which it finds through advisory locks. |

## Options

- Use one of the four crates.
- Write the store as a durably crate, under the rules of the other durably crates.

## Decision

The owner picked the second option, and asked for an interface general enough for other projects, because the durably crates are meant to be published.

- The state of the services becomes event sourced, the wallet first: [#158](https://github.com/chrysaor/jaypay-rs/issues/158) records its events next to its row, and [#159](https://github.com/chrysaor/jaypay-rs/issues/159) makes the events the source and the row a copy written in the same transaction. The ledger stays, as a copy.
- `durably-events` is the store. It is three things: `append` at an expected version on the connection of the caller, `read_stream`, and `read_all` from a position. `load` folds a stream with a function. It has no command bus, no handler registry, no aggregate trait and no type of JayPay.
- A stream is a kind and an id, both text. One thing is one stream. Tags that join several streams into one decision, as `disintegrate` and Axon Framework 5 have them, are left out.
- Two appends at one version cannot both commit, through a unique constraint and `ON CONFLICT DO NOTHING`, so a conflict is an answer and not a failed statement, and the transaction of the caller stays usable.
- `read_all` orders the events by the transaction that wrote them and then by a counter, and returns only the events of transactions older than every open one, `pg_snapshot_xmin`. No event can appear behind a reader. An event is stored with the higher of the number of its own transaction and the number of the event before it in its stream, which keeps a stream in order in `read_all` without refusing an append, see [#162](https://github.com/chrysaor/jaypay-rs/issues/162). The first version refused such an append as `Overtaken`, and a request of money-service that asks membership-service between its first write and its change of the wallet would have met that under load.
- From the crates above it takes the transaction of the caller, as `eventastic` allows it, the id of an event that makes an append idempotent, also `eventastic`, and the line below which a read is safe, as `disintegrate` has it, drawn with the snapshot of PostgreSQL instead of advisory locks.

## What we gave up

- The users, the tests in production and the maintainers of an existing crate. The store is ours to keep correct.
- A long transaction anywhere in the database server holds every reader of `read_all` back. A transaction in another database of a PostgreSQL 19 server held the line in a trial on 2026-12-04.
- The order of `read_all` rests on the transaction counter of the server. A table copied into a new server by dump and restore keeps its numbers while the counter starts again, and that has to be handled before the first append there.
- No snapshots, so a long stream is read from its first event on every command.
- An event is never rewritten, so a service reads every format it ever wrote.

## When to decide again

- When [#155](https://github.com/chrysaor/jaypay-rs/issues/155) or [#159](https://github.com/chrysaor/jaypay-rs/issues/159) shows that a stream is too long to read on every command: snapshots.
- When a decision needs the events of several streams at once: tags.
- When the durably crates move to a repository of their own.

## Links

- Issues [#157](https://github.com/chrysaor/jaypay-rs/issues/157), [#158](https://github.com/chrysaor/jaypay-rs/issues/158), [#159](https://github.com/chrysaor/jaypay-rs/issues/159), [#155](https://github.com/chrysaor/jaypay-rs/issues/155)
- Decisions [0008](../0.10.0/0008-durably-crates-start-in-jaypay-rs.md), [0010](../0.10.0/0010-saga-steps-call-other-services-over-http.md), [0013](../0.10.0/0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md), [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md)
