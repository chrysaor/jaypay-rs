# 0320. An environment on 0.23.0 does not go back to the old payouts

## Release

0.23.0

## Status

accepted

## Context

0.23.0 replaces one transfer for each payment with one batch a banking day for each merchant, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). A failed release was so far answered by running the release before it on the schema as it is, and the changelog named 0.22.0 as the oldest release to go back to.

0.22.0 does not read `payout_batch`. To it a payment that a batch paid is a payment nobody paid out. The two closures of the old sender are rows that only 0.23.0 reads. What of this 0.22.0 really does on such a database was tested with its statements and not yet with its image.

## Options

1. Keep the way back to 0.22.0. The old sender and its tables stay in use until a later release, and going back after a batch needs steps by hand that keep each paid payment from the old sender.
2. Allow it only until the first batch of an environment was paid.
3. Never go back past 0.23.0. A fault is answered by a stop of every payout and a corrected release.

## Decision

Option 3. The owner decided it on 2026-12-31.

- **The rule has no condition on the batches**, because whoever takes a deployment back in an incident should not have to find out first whether a batch was sent.
- **The schema still works for both releases during the rollout.** The rule on [schema changes](../../../../CONTRIBUTING.md#schema-changes) stays: instances of both run side by side until the last one is replaced. A rollout that fails halfway is finished and not undone.
- **Turning the batches off is not going back.** It stops new batches and leaves the old sender closed.
- **Before the old sender is removed**, the image of 0.22.0 is started on a database where batches were paid, and what it tries is recorded in the issue. That run does not reopen the way back. It tells how much depends on nobody starting it.

## What we gave up

- The quickest answer to a bad release. While a corrected one is made, merchants may wait for their payouts, and a fault that has nothing to do with payouts cannot be answered with 0.22.0 either.
- Nothing in 0.22.0 refuses to start on the database of 0.23.0. The rule is held by the person who deploys.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The oldest release to go back to](../../../runbooks/release-flow.md#the-oldest-release-to-go-back-to), [the stop of the payouts](../../../runbooks/payout-stop.md)
