# A test dependency turned on a feature the image lacked

## What happened

The PR that closes a batch of payouts passed every CI check. The Smoke run of its branch, before the merge, failed while it built the images: `money-service` used `time::serde::rfc3339`, and the `serde` feature of `time` was off.

## Cause

`money-service` did not ask for the feature. A dependency that only its tests use turned it on, and Cargo gives one build of a crate the features that every part of that build asks for. The image is built without the tests, so there the module did not exist.

## Fix

`money-service` names the `serde` feature of `time` in its own `Cargo.toml`.

## Why the checks missed it

`make verify` runs clippy with `--all-targets` and then the tests. Both builds include the dependencies of the tests. No step of CI on a PR builds a service the way its image does.

## What changed so it is caught next time

No check was added to `make verify`. The Smoke run of the branch before the merge builds the images and is what caught it. Before the push, `cargo check --workspace --exclude compose-identity` in `backend/` shows the same error, because it leaves out the dependencies of the tests.
