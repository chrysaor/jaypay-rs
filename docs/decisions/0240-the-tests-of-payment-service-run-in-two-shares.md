# 0240. The tests of payment-service run in two shares

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

33 successful CI runs on pull requests up to 2026-12-25 took 17 to 42 minutes, with a median of 30. The job of the fourth share of money-service took 27 minutes on average and the job of payment-service 18, while the other jobs of the backend took 9 to 13.

- Ten test binaries of money-service had no measured time, `cash_pass` with 378 seconds among them, and all of them ran in the fourth share. `payout_obligations` had 67 seconds and took 322.
- The test binaries of payment-service took 10 minutes in two of three runs and 20 in the third.
- Decision [0199](0199-ci-runs-the-tests-of-money-service-in-four-shares-balanced-by-measured-time.md) asks to decide again when the longest share takes longer than the job of payment-service.

## Options

1. Measure money-service again and leave payment-service in one job. Its job is then the longest whenever its runner is slow.
2. Measure money-service again and split payment-service in two with the shares of 0199.

## Decision

The owner chose option 2 on 2026-12-25.

- The part `payment` runs in two jobs, `share: 1/2` and `2/2`.
- `scripts/verify/backend-timings.json` holds the median of three runs of 2026-12-25 for each test binary of money-service and payment-service. By these times each share of money-service has 14 minutes of tests and each share of payment-service 5, before the build.
- money-service stays at four shares. No test is removed.

## What we gave up

- One more job builds the tests of payment-service, 2 to 3 minutes of a runner in each run.
- The times go stale as before. A binary that grows moves the balance until someone measures again.

## When to decide again

When one share of the backend takes 5 minutes longer than the others in most runs, or when a new binary without a measured time takes more than a minute.

## Links

- [#797](https://github.com/chrysaor/jaypay-rs/issues/797)
- [0199](0199-ci-runs-the-tests-of-money-service-in-four-shares-balanced-by-measured-time.md)
