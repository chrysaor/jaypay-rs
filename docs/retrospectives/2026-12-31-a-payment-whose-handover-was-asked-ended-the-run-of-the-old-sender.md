# A payment whose handover was asked ended the run of the old sender

## What happened

A design review of the rehearsal of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) read that a run of the old sender ends with an error when it reaches a payment that has a row in `old_payout_handover` and no attempt. A test reproduced it: `settle_paid_payments` answered `StoreFailed`, and a payment of the same merchant that came after it stayed `PAID`. Every run ended at the same payment, so no payment after it was paid by the old sender until a person ended the row. No release has the handover, and no environment asked for one.

The row is written for a payment the old sender never tried, by a raise or by the handover of a recorded payout, and it stays asked while the bank or the ledger does not answer and for good once it is refused. The old sender runs again when the cutover is given up before the closure and the stop is lifted, or on an instance that still has `PAYMENT_PREPARE_PAYOUTS` off.

## Cause

`attempt` of the store writes no attempt for a payment that has a row, which is the rule of [0305](../decisions/archive/0.23.0/0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md). It then read the last attempt of the payment and answered an error when there was none. With a refused attempt before the row there is a last attempt, and that was the only case the rule was written for. The payments without an attempt came later, with [0307](../decisions/archive/0.23.0/0307-a-payout-the-old-sender-never-tried-is-raised-with-the-mark-of-a-handover.md) and [0309](../decisions/archive/0.23.0/0309-a-recorded-payout-the-old-sender-never-tried-is-handed-over-or-settled.md). The run stops at the first error of the store, so one such payment ended it for every merchant.

## Fix

`attempt` answers that there is no attempt, and the run writes a warning that names the payment and why nothing is sent, sends nothing for it and goes on with the next payment. The row is not changed and still needs its end.

A payment whose row was written for a raise has no record at the ledger. The old sender records its payout before it tries to write the attempt, so such a row ends as refused with `LEDGER_HOLDS_THE_PAYOUT` when the same request is sent again. 0307 gave that up, and the runbook raises only while the stop is in force.

## Why the checks missed it

The test of the rule for a payment without an attempt, `the_old_sender_writes_no_first_attempt_for_a_recorded_payout_whose_handover_was_asked`, called the store alone and asserted that it answers an error. No test ran the old sender over such a payment together with another one.

## What changed so it is caught next time

`the_old_sender_passes_over_a_payment_whose_handover_was_asked_and_pays_the_ones_after_it` runs the old sender over a raised row, a row of a recorded payout and a payment after them. It failed before the fix with the error of the run and the last payment still `PAID`.
