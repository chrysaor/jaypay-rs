# 0178. CI runs the tests of money-service in two halves

## Release

0.21.0

## Status

superseded by [0199](../0.22.0/0199-ci-runs-the-tests-of-money-service-in-four-shares-balanced-by-measured-time.md)

## Context

Decision [0153](../0.20.0/0153-ci-caches-the-cargo-build-and-runs-the-backend-tests-in-four-jobs.md) gave money-service a part of its own. In [#752](https://github.com/chrysaor/jaypay-rs/issues/752) the owner asked to run a test that takes much longer than the others in parallel. In the last three successful runs of a pull request the part `money` took 16 to 17 minutes and the next longest 10 to 15. Of the 1008 seconds of its step, about 200 built the tests and 783 ran 58 test binaries one after the other.

## Options

1. Run the test binaries of money-service in two jobs, each with about half of the time.
2. Run the test binaries of one job at once with cargo-nextest.

The owner chose 1. 2 starts the PostgreSQL containers of many binaries at once on one runner, the risk decision 0153 already named.

## Decision

- The part `money` runs in two jobs of the matrix, `half: first` and `half: second`, and `VERIFY_BACKEND_HALF` tells `make verify STEPS=backend` which half to run.
- `scripts/verify/backend-halves.json` names the test binaries of the second half. The first runs the unit tests, the binaries the list does not name and the doc tests, so a new test file runs in the first half without a change of the list.
- `scripts/verify/backend_halves.py` fails the step when a name on the list is not a file of `tests/`, or when the list names every binary. `scripts/verify/ci_workflow.py` fails when a crate runs in one half only, or when a part split in halves names more than one crate.
- Both halves restore the cache of the part `money`, and only the first saves it.
- `make verify STEPS=backend` without `VERIFY_BACKEND_HALF` runs every test as before.

## What we gave up

- The list holds the binaries by the time they took in one run. A binary that grows longer moves the balance, and someone moves it by hand.
- The two halves build the same tests twice, so the minutes of the runners grow by one build.

## When to decide again

- When one half takes much longer than the other, or another part becomes the longest.
- When the tests of a crate can run at once on one runner without the failures that come from the runner.

## Links

- [#752](https://github.com/chrysaor/jaypay-rs/issues/752)
- [0153](../0.20.0/0153-ci-caches-the-cargo-build-and-runs-the-backend-tests-in-four-jobs.md)
