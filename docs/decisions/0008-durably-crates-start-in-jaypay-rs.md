# 0008. The durably crates start in the backend workspace of jaypay-rs

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

The services that the Java version ran on Axon Framework need what Axon gave the top-up saga: a transactional outbox, an inbox that drops a repeated message, deadlines that survive a restart and run once, and a saga on top of them. [#2](https://github.com/chrysaor/jaypay-rs/issues/2) asks for them as the crates `durably-outbox`, `durably-inbox`, `durably-deadline` and `durably-saga` in `backend/`, on PostgreSQL with `sqlx`, inside the transaction of the caller, for several instances of a service that stop and start at any time. The owner wants to publish them later, so they hold no JayPay type. A first draft of the crates was written in a repository of its own.

## Options

Only one was recorded: the owner chose to start the crates in jaypay-rs and publish them later.

## Decision

- The crates live in `backend/libs`: `durably-core`, the retry delay and worker loop that the others share, `durably-outbox`, `durably-inbox`, `durably-deadline`, `durably-saga`, `durably`, which re-exports the four under a feature each, and `durably-testkit`, the PostgreSQL container of their tests, which is not published. None of them depends on `jaypay-common` or names a JayPay type. They take their versions from `[workspace.dependencies]` like every other crate, keep the version `0.1.0` and the license `MIT OR Apache-2.0` of the draft, and are not marked `publish = false`.
- Each crate ships its schema as `MIGRATIONS`, a list of SQL strings that the caller applies with its own migration tool.
- The recharge saga of Java 0.9.0, written with `durably-saga`, and the scenarios of the `RechargeSaga*Test` classes live in `backend/libs/recharge-saga`, a crate of its own that is not published, so the JayPay types stay out of the durably crates. The Dockerfile copies the crates of `libs` and `services` only, which is why it is not in a directory of its own outside them. Decision [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md) moved the saga and its scenarios into money-service and deleted the crate.
- No service uses the crates yet. Decision [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md) made money-service the first.

## What we gave up

- The crates take the features the workspace sets for `sqlx` and `tokio`, which are wider than a library needs. The workspace gained the `json` feature of `sqlx` and the `time` feature of `tokio` for them.
- The `migrations` step of `make verify` looks only under `backend/services`, so it does not notice a change to a SQL file of a durably crate.

## When to decide again

When the owner publishes the crates.

## Links

- Issue [#2](https://github.com/chrysaor/jaypay-rs/issues/2)
