# 0151. CI runs the whole gate on every pull request, and an agent runs the affected scope

## Release

0.19.0

## Status

accepted, the whole backend on every pull request superseded by [0294](../0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md)

## Context

An agent ran the whole `make verify` on a laptop before every push and waited for it, over 30 minutes, most of it in `backend`. CI ran the same gate again on the pull request, though the backend and the frontend jobs ran only when a file under their folder changed. The repository is public, so CI costs nothing. The owner decided on 2026-12-13 to stop waiting for the whole gate locally, and that the condition of done does not change: every step of `make verify` passes, [#584](https://github.com/chrysaor/jaypay-rs/issues/584).

## Options

- Keep the path filters of CI and count a skipped job as a pass for a folder that did not change.
- Run every step in CI on every pull request.

## Decision

- CI runs every step of `make verify` on every pull request. `scripts/verify/ci_workflow.py` fails when the backend or the frontend job runs only for some changes. The self-test keeps its filter.
- Work is done once every step passed in CI on its pull request.
- Before a push, an agent runs the affected scope: out of CI, the `backend` step tests the crates that changed against `origin/develop` and the crates that depend on them, and `VERIFY_BACKEND=all` tests them all. It runs a new test that waits on a processor, Kafka, a scheduler or polling five times, and the changelog check.
- The pull request opens as a draft, so Codex reviews it only once CI passed and it is marked ready. A failed step is reproduced and fixed locally.
- `make verify` prints how long each step took.

## What we gave up

- A pull request that changes only documents waits for the backend tests in CI.
- A failure shows up after the agent moved on to other work and has to come back to it.
