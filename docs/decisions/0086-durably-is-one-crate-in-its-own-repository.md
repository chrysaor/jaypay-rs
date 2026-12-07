# 0086. durably is one crate in its own repository, and the services take it from crates.io

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

The outbox, the inbox, the deadlines, the sagas and the event store grew in `backend/libs` as seven crates and a test kit. The owner wants them to be a Rust package that anybody can use, and decided on 2026-12-07 to move them to a public repository named `durably` and to crates.io.

## Options

- Seven crates on crates.io, one for each part, as they were in `backend/libs`.
- One crate with the parts as modules behind features, and the test kit next to it, not published.

## Decision

One crate. `durably` 0.1.0 holds the modules `outbox`, `inbox`, `deadline`, `saga` and `events`, each behind a feature of its name, and lives in [chrysaor/durably](https://github.com/chrysaor/durably) with its own checks and releases. `backend/Cargo.toml` names its version, each service turns on the features it uses, and `backend/libs` keeps only `common`.

The migrations that 0.14.0 released under `backend/libs/durably-*` are now files of the crate. `scripts/check-migrations.py` compares each of them with the file `migrations/<part>/<name>` of the durably version in `Cargo.lock`, and fails when the crate holds another text or no such file.

## What we gave up

- A change to durably is a release there and a version bump here, two pull requests instead of one.
- The crate does not turn on TLS for `sqlx`. The workspace turns it on in its own `sqlx` dependency.
- The tests of durably no longer run in `make verify` of this repository. They run in the checks of its own.

## When to decide again

When a part has to be released on its own schedule, or a user needs one part without the dependencies of the others and the features do not give that.

## Links

- [#308](https://github.com/chrysaor/jaypay-rs/issues/308)
- [durably 0.1.0](https://github.com/chrysaor/durably/releases/tag/v0.1.0)
