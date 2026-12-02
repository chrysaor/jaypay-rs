# 0017. The durably crates are licensed under MIT or Apache-2.0, with both texts in each crate

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

The durably crates declare `license = "MIT OR Apache-2.0"` and the repository ships one `LICENSE` file with the MIT text. The Apache License 2.0 asks that its text goes with the work, so the declaration and the files disagreed. The crates are meant to be published later, see [decision 0008](0008-durably-crates-start-in-jaypay-rs.md).

## Options

- Declare MIT only, to match the file the repository has.
- Keep both and add the Apache-2.0 text.

## Decision

- The owner chose both on 2026-12-02.
- Each durably crate, `durably-testkit` included, has `LICENSE-MIT` and `LICENSE-APACHE` next to its `Cargo.toml`, so a published crate carries both texts. Each README that a crate has says so.
- The repository keeps its MIT `LICENSE`. The rest of JayPay stays under MIT only.

## What we gave up

- The same two texts are stored once per crate, seven times.

## When to decide again

When the crates move to a repository of their own, where one copy at its root is enough.

## Links

- Issue [#74](https://github.com/chrysaor/jaypay-rs/issues/74)
- Decision [0008](0008-durably-crates-start-in-jaypay-rs.md)
