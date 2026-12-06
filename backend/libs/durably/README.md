# durably

Outbox, inbox, deadlines and sagas on PostgreSQL, for services that run as several processes that can stop at any time. Each crate runs on `sqlx` and `tokio`, with no server of its own and no message broker.

| Crate | What it does |
| --- | --- |
| [`durably-outbox`](../durably-outbox) | Stores messages in your transaction and sends them at least once, in commit order per key, through a `Transport` you write. |
| [`durably-inbox`](../durably-inbox) | Drops repeated messages, in the transaction that handles them. |
| [`durably-deadline`](../durably-deadline) | Stores deadlines in your transaction and runs each due one through a handler you write, with retries. |
| [`durably-saga`](../durably-saga) | Runs state machines whose steps each commit in one transaction of yours, with their outbox messages, their deadline and the inbox record of the message. It builds on the three above. |
| [`durably-events`](../durably-events) | Appends events to streams in your transaction, at the version you expect, and reads every event in one order that never skips one. |
| `durably` | Re-exports the five crates above, each under a feature. |
| [`durably-core`](../durably-core) | The retry delay and the worker loop that the outbox and the deadlines share. |

## Features

`durably` re-exports `durably-outbox`, `durably-inbox`, `durably-deadline`, `durably-saga` and `durably-events`, each under a feature of the same name. Every feature is on by default.

```toml
[dependencies]
durably = { version = "0.1", default-features = false, features = ["outbox", "inbox"] }
```

The `saga` feature turns on the other three, since a saga needs their tables and runs its deadlines with a `deadline::DeadlineWorker`.

## Rules that every crate follows

- Every write that you start runs on the executor that you pass, usually your transaction. It commits or rolls back with your own changes.
- The database clock decides every time: due times, retry times, and leases. The clock of a worker never does.
- A worker holds a row with a lease. When the lease ends, another worker can take the row over. A worker that finishes after its lease was taken over is rejected by the lease token.
- A worker takes only the kinds it knows. During a rolling deployment, an old worker leaves a row of a new kind for a new worker.
- Payloads are any `serde` value, stored as `jsonb`.

## Tables and schemas

Each crate exposes its SQL as `MIGRATIONS`, a list to apply once, in order, with your migration tool. Apply the saga's after the outbox, the inbox and the deadlines. The table names are fixed: `durably_outbox`, `durably_inbox`, `durably_deadline`, `durably_saga` and `durably_event`. To put them in another schema, set the `search_path` of the connections that migrate and use them. The crates take no table prefix and no schema name.

## Run the tests

The integration tests start PostgreSQL 18 with Testcontainers, so Docker must be running. `make test` at the root of the repository runs them with the rest of the backend, and `make verify STEPS=backend` adds `cargo fmt --check` and `cargo clippy` with every warning an error.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your option. A contribution you submit for inclusion in this crate is licensed under both, without additional terms.
