# 0199. CI runs the tests of money-service in three shares balanced by measured time

## Release

0.22.0

## Status

accepted

## Context

Decision [0178](0178-ci-runs-the-tests-of-money-service-in-two-halves.md) ran the tests of money-service in two halves cut by a list kept by hand. On the run of `develop` at 18a54448 the second half took 18 minutes and the first 14, the longest jobs of the gate, and every new test binary landed in the first. [#797](https://github.com/chrysaor/jaypay-rs/issues/797) proposed three shares balanced by the measured time of each binary, the way the self-test is cut in shares.

## Options

1. Three shares, each binary placed by its measured time, kept in the repository.
2. Keep the two halves and move binaries on the list by hand.
3. Cut a share by the tests inside a binary, with name filters.

The issue chose 1. 2 is what 0178 gave up. 3 needs the list of the tests of every binary before the run and starts the PostgreSQL of one binary in several jobs.

## Decision

- The part `money` runs in three jobs of the matrix, `share: 1/3`, `2/3` and `3/3`, and `VERIFY_BACKEND_SHARE` tells `make verify STEPS=backend` which share to run.
- `scripts/verify/backend-timings.json` holds the seconds each test binary of money-service took in CI. `scripts/verify/backend_shares.py` places the binaries, the longest first, each in the share with the least time so far. The first share also runs the unit and the doc tests.
- A binary the file does not know runs in the share with the least time, and the step names it. A name in the file that is no file of `tests/`, a name measured twice, or more shares than binaries fails the step. `scripts/verify/ci_workflow.py` fails when a crate is not tested in every share from 1/n to n/n once, or when a share names more than one crate.
- `python3 scripts/verify/backend_shares.py measure . money-service <log>...` writes the times from the logs of the jobs of a run.
- Every share restores the cache of the part `money`, and only the first saves it.

## What we gave up

- The times are those of one run. A binary that grows moves the balance until someone measures again.
- Three jobs build the same tests three times, so the minutes of the runners grow by one more build.

## When to decide again

- When the longest share takes longer than the job of payment-service.
- When the tests of a crate can run at once on one runner without the failures that come from the runner.

## Links

- [#797](https://github.com/chrysaor/jaypay-rs/issues/797)
- [0178](0178-ci-runs-the-tests-of-money-service-in-two-halves.md)
