# 0199. CI runs the tests of money-service in four shares balanced by measured time

## Release

0.22.0

## Status

accepted

## Context

Decision [0178](archive/0.21.0/0178-ci-runs-the-tests-of-money-service-in-two-halves.md) ran the tests of money-service in two halves cut by a list kept by hand. On the run of `develop` at 18a54448 the second half took 18 minutes and the first 14, the longest jobs of the gate, and every new test binary landed in the first. [#797](https://github.com/chrysaor/jaypay-rs/issues/797) proposed three shares balanced by the measured time of each binary, the way the self-test is cut in shares. On the first run of three shares, on #809, the shares took 14, 14 and 19 minutes against 14 for payment-service: a slower runner made one share 37% longer than measured, and three shares left no room for it.

## Options

1. Four shares, each binary placed by its measured time, kept in the repository.
2. Three shares, as the issue proposed.
3. Keep the two halves and move binaries on the list by hand.
4. Cut a share by the tests inside a binary, with name filters.

The owner chose 1 after the run of three shares. 2 leaves about 14 minutes a share, no shorter than payment-service on a slow runner. 3 is what 0178 gave up. 4 needs the list of the tests of every binary before the run and starts the PostgreSQL of one binary in several jobs.

## Decision

- The part `money` runs in four jobs of the matrix, `share: 1/4` to `4/4`, and `VERIFY_BACKEND_SHARE` tells `make verify STEPS=backend` which share to run.
- `scripts/verify/backend-timings.json` holds the seconds each test binary of money-service took in CI. `scripts/verify/backend_shares.py` places the binaries, the longest first, each in the share with the least time so far. The first share also runs the unit and the doc tests.
- A binary the file does not know runs in the share with the least time, and the step names it. A name in the file that is no file of `tests/`, a name measured twice, or more shares than binaries fails the step. `scripts/verify/ci_workflow.py` fails when a crate is not tested in every share from 1/n to n/n once, or when a share names more than one crate.
- `python3 scripts/verify/backend_shares.py measure . money-service <log>...` writes the times from the logs of the jobs of a run.
- Every share restores the cache of the part `money`, and only the first saves it.

## What we gave up

- The times are those of one run. A binary that grows moves the balance until someone measures again.
- Four jobs build the same tests four times, so the minutes of the runners grow by two more builds than the halves.

## When to decide again

- When the longest share takes longer than the job of payment-service.
- When the tests of a crate can run at once on one runner without the failures that come from the runner.

## Links

- [#797](https://github.com/chrysaor/jaypay-rs/issues/797)
- [0178](archive/0.21.0/0178-ci-runs-the-tests-of-money-service-in-two-halves.md)
