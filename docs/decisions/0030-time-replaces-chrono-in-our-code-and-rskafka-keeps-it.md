# 0030. time replaces chrono in our code, and rskafka keeps it

## Release

0.12.0 (unreleased)

## Status

accepted

## Context

RustSec lists chrono as unmaintained, RUSTSEC-2026-0543, and `backend/deny.toml` ignores that advisory. [#101](https://github.com/chrysaor/jaypay-rs/issues/101) asks to replace chrono. The code of this repository used it in 33 files and sqlx used it for the timestamp columns. rskafka 0.6.0, the newest release of the Kafka client, depends on chrono for the timestamp of a record and has no feature that turns it off.

## Options

- Keep chrono everywhere until rskafka drops it.
- Replace chrono with `time` in our code and in sqlx now, and keep it only where rskafka brings it.
- Change the Kafka client.

## Decision

The owner picked the second option.

- The services and `backend/libs/common` use `time`. sqlx is built with its `time` feature and without `chrono`.
- `jaypay_common::instant` writes and reads an instant as text. It writes what chrono wrote: UTC with `Z`, and no, three, six or nine fraction digits, or always three for the messages of top-ups. `backend/libs/common/tests/instant.rs` holds the values that chrono 0.4.45 wrote and read, and the functions must give the same.
- chrono is no dependency of any crate of this repository. `jaypay_common::producer` turns an instant into the chrono type of rskafka at the one place where a record gets its timestamp.
- The ignore in `backend/deny.toml` stays and names rskafka as its reason.

## What we gave up

- The advisory is still ignored, because chrono is still built.
- A text with the second 60, a leap second, is no longer read. chrono read it. A Kafka message with such an instant is skipped as unreadable.
- An instant after the year 9999 cannot be held. chrono held it.

## When to decide again

When rskafka releases a version without chrono: remove the ignore from `backend/deny.toml`.

## Links

- Issue [#101](https://github.com/chrysaor/jaypay-rs/issues/101)
