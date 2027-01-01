# 0337. The payment row decides whether a close is pending

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Decision [0158](archive/0.20.0/0158-a-pending-close-of-a-payment-is-the-time-it-was-asked-on-the-payment.md) put the time a staff member asked to close a payment in `payment.close_requested_at` and left the decision with the last `RETRY` or `CLOSE` row of `review_action`, because the release before did not write the column. Every release since 0.20.0 writes both. Three steps of [#666](https://github.com/chrysaor/jaypay-rs/issues/666) were left: fill the closes that were asked before the column, let the column decide, and let a late answer of a close undo no newer retry.

## Options

For the closes that were asked before the column:

1. Service code that fills them under the lock of each row, as the issue says.
2. One migration.

1 is code that runs for ever for rows that can only be there once, and it would come before the decision reads the column or the first requests after the start would pay a payment that is being closed. 2 runs before the release takes a request, and no branch for the old rows is left. It is safe only when it cannot overwrite a retry that 0.23.0 commits at the same moment.

## Decision

- Migration `0089` fills `close_requested_at` of each `REQUESTED` payment that has none and has a `CLOSE` row with the outcome `STARTED` and no later `RETRY`. The time is that of the first such row, as 0.23.0 would have written it. A `CLOSE` row with an answer does not count, because it can be the late answer of a close that was retried since.
- The migration takes `payment` in `EXCLUSIVE` mode first. 0.23.0 locks the row of the payment before it writes a retry or a close, so the lock of the table waits for each one under way and holds back the next, and the statement after it reads what they committed. Without it the fill waits for the row of a retry and then overwrites it, which a test shows. Reads go on. The lock waits at most five seconds, and it is held for as long as it takes to read `review_action`, which has one row for each action of a person, and to change the payments it names by their key. No payment is read that no person acted on.
- While 0.23.0 and 0.24.0 run together both write the column, so nothing is left to fill after the migration. 0.23.0 still decides by the history until it is gone.
- A repeated request, the approval of a checkout session and the Reviews list read the column. So does the sweep: it leaves a payment whose close is pending alone also when a release allows more sweeps than the payment used, and such a payment stays on the list.
- Only the start of a close sets the time. An answer that arrives after a retry keeps its row in `review_action` and blocks nothing.
- The gauge `jaypay_payment_close_rules_disagree` is gone with the second rule. No alert or dashboard read it.

## What we gave up

- Writes to `payment` wait while the migration runs. A request that waits longer than its limit for a lock fails and is sent again.

## When to decide again

As in 0158, when the merchant or the customer has to see that a payment is being closed.

## Links

- [#666](https://github.com/chrysaor/jaypay-rs/issues/666)
