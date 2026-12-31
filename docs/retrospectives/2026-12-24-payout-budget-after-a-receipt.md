# A payout receipt and a later hold gave different budget answers

## What happened

On develop the normal build refused the next payout after a verified movement and a new verification round. In the test build a later ledger hold on the first payout still left room for the second payout. Both cases used a limit of one unresolved payout and a simulated bank. Dispatch remained disabled.

## Cause

The budget read used the same feature condition for the simulated cancellation and the committed movement. The receipt handler in [#943](https://github.com/chrysaor/jaypay-rs/pull/943) can commit the movement in the normal build. The budget read also ignored evidence holds committed after that movement.

## Fix

Count an outstanding reservation again when the ledger holds its evidence. Otherwise a committed movement frees unresolved capacity in both builds. The original round keeps the charge. The cancellation path remains isolated.

## Why the checks missed it

The test dependency of money-service enables `failpoints`. The tests also ended before another grant could compete for capacity after a hold and a change of round.

## What changed so it is caught next time

The [receipt tests](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/backend/services/money-service/tests/payout_obligations/recovery_grant/receipt.rs) compare the next grant with and without a ledger hold and require inquiry on a repeat. For this review a second copy of the grant library compiled without `failpoints` reproduced the refusal against the same database. That separate build check is local and does not run in CI.
