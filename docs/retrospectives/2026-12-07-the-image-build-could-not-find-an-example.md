# The image build could not find the example of durably-saga

## What happened

The Smoke workflow failed on `develop` on 2026-12-07, after the pull request that gave durably-saga a runnable example. `make images` ended with `can't find trip example at examples/trip.rs`. The pull request itself had passed every check.

## Cause

`backend/Dockerfile` builds the dependencies from a skeleton of the workspace, every manifest with an empty `src/lib.rs` or `src/main.rs`, so that a change of the code does not build them again. `libs/durably-saga/Cargo.toml` declares `[[example]] name = "trip"` to run the example as a test. A target that a manifest declares must have its file, and the skeleton held no `examples/`, so cargo refused the manifest.

## Fix

The loop that makes the skeleton moved from the Dockerfile into `backend/skeleton.sh`, which also writes a stub for every example a crate has.

## Why the checks missed it

`make verify` does not build the images. Smoke does, and it runs on a push to `develop` and not on a pull request, so the first run with the example was after the merge.

## What changed so it is caught next time

The `backend` step of `make verify` makes the skeleton with the same script and runs `cargo fetch --locked` on it, which reads every manifest the way the image build does. With the old loop that command fails with the message of the workflow, and with the new script it passes. `cargo metadata` was tried first and did not fail, so it is not used.

## What an operator does with a cluster that ran the code

Nothing. No image was built from the broken commits, so none was published.
