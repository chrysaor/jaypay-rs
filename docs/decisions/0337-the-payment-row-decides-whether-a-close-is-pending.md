# 0337. The payment row decides whether a close is pending, and a payment paid despite it waits for a person

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Decision [0158](archive/0.20.0/0158-a-pending-close-of-a-payment-is-the-time-it-was-asked-on-the-payment.md) put the time a staff member asked to close a payment in `payment.close_requested_at` and left the decision with the last `RETRY` or `CLOSE` row of `review_action`, because the release before did not write the column. Every release since 0.20.0 writes both. Three steps of [#666](https://github.com/chrysaor/jaypay-rs/issues/666) were left: fill the closes that were asked before the column, let the column decide, and let a late answer of a close undo no newer retry.

A debit that passed its check before the close was written can still be applied first. The payment then ends `PAID`, the payer was debited once and the ledger agrees, but a person meant to stop it, and only an error in the log said so ([#669](https://github.com/chrysaor/jaypay-rs/issues/669)).

## Options

For the closes that were asked before the column:

1. Service code that fills them under the lock of each row, as the issue says.
2. One migration.

1 is code that runs for ever for rows that can only be there once, and it would come before the decision reads the column or the first requests after the start would pay a payment that is being closed. 2 runs before the release takes a request, and no branch for the old rows is left. It is safe only when it cannot overwrite a retry that 0.23.0 commits at the same moment.

For knowing that a payment was paid despite a close:

1. Read it from `review_action`: a close with the outcome `DEBIT_APPLIED`. It misses a payment that a repeated request paid while the close had no answer, it lists one that was tried again since the close, and the order of the history decides again.
2. A second time beside `close_requested_at`, written when the payment is paid.
3. Keep `close_requested_at` when the payment ends `PAID`, and clear it only when a retry takes the close back or the payment ends `FAILED`. A paid payment that has it was paid despite a close.
4. A table of such payments.

2 and 4 store what 3 has in the row already. Until now every end of a payment cleared the time. 0.23.0 reads it of `REQUESTED` payments only, so a paid payment that keeps it changes nothing there.

For ending the wait, the time could be cleared or a second column set. Clearing it loses from the row that there was a close, and an acknowledged payment would look like one that 0.23.0 paid without the mark.

## Decision

- Migration `0089` fills `close_requested_at` of each `REQUESTED` payment that has none and has a `CLOSE` row with the outcome `STARTED` and no later `RETRY`. The time is that of the first such row, as 0.23.0 would have written it. A `CLOSE` row with an answer does not count, because it can be the late answer of a close that was retried since.
- The migration takes `payment` in `EXCLUSIVE` mode first. 0.23.0 locks the row of the payment before it writes a retry or a close, so the lock of the table waits for each one under way and holds back the next, and the statement after it reads what they committed. Without it the fill waits for the row of a retry and then overwrites it, which a test shows. Reads go on. The lock waits at most five seconds, and it is held for as long as it takes to read `review_action`, which has one row for each action of a person, and to change the payments it names by their key. No payment is read that no person acted on.
- While 0.23.0 and 0.24.0 run together both write the column, so nothing is left to fill after the migration. 0.23.0 still decides by the history until it is gone.
- A repeated request, the approval of a checkout session and the Reviews list read the column. So does the sweep: it leaves a payment whose close is pending alone also when a release allows more sweeps than the payment used, and such a payment stays on the list.
- Only the start of a close sets the time in a running payment. An answer that arrives after a retry keeps its row in `review_action` and blocks nothing.
- The gauge `jaypay_payment_close_rules_disagree` is gone with the second rule. No alert or dashboard read it.

- `CONCLUDE`, the one statement that ends a payment, keeps `close_requested_at` of a payment that ends `PAID`. Migration `0090` adds the nullable `close_acknowledged_at` and fills `close_requested_at` of the `PAID` and `SETTLED` payments whose close was not taken back by a retry, so what was paid before this release is listed too. The `ALTER TABLE` holds the table until the fill is done, which reads what the fill of `0089` reads.
- The list is the `PAID` and `SETTLED` payments with the first time, without the second, and with refunds that `SUCCEEDED` below the price. A payout does not take a payment off it. A refund that is refused, that waits or that covers a part does not either: only the whole price back answers the close, and a person who finds a part enough acknowledges the payment.
- An acknowledgement needs a reason and a reference. It locks the payment first and reads the refunds after that, so one that waited for the last refund is refused and two at once write one row of `review_action`.
- 0.23.0 clears the time of a payment it pays while both releases run. Each round of the sweep gives it back from the history, by the rule of the migration and only where both times are null, so no such payment is missed and an acknowledged one does not return. This is the one place where the history is still read, and 0.25.0 deletes it with `tests/closes_of_0_23_0.rs`.
- One alert, `PaymentWaitsForAPerson`, takes the place of `PaymentSweepGaveUp` and fires for both lists of payments on the Reviews page. Both ask the same people to open the same page within the same working day, so a second alert would only be a second message. Its two halves are joined with `or`, so it also fires while an instance of 0.23.0 serves only the first gauge.
- No index is added. `payment` has none for the payments in review either, both for the reason of [0160](archive/0.20.0/0160-the-public-id-columns-come-without-an-index-until-a-read-by-public-id-needs-one.md), and the new count takes the place of the count of the two rules, so each round reads the table as often as before.

## What we gave up

- A paid payment says that a close was asked for good, also after the acknowledgement.
- The alert no longer says how many payments wait. The page does.
- Writes to `payment` wait while the migration runs. A request that waits longer than its limit for a lock fails and is sent again.

## When to decide again

When a read of `payment` in each round of the sweep costs too much, an index for both lists is worth its build. Also, as in 0158, when the merchant or the customer has to see that a payment is being closed.

## Links

- [#666](https://github.com/chrysaor/jaypay-rs/issues/666)
- [#669](https://github.com/chrysaor/jaypay-rs/issues/669)
- [#664](https://github.com/chrysaor/jaypay-rs/issues/664)
