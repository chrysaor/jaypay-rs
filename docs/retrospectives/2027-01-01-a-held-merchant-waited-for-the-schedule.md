# A held merchant waited for the schedule when no other merchant was due

## What happened

CI of an unrelated PR failed in `any_order_of_payments_repeats_crashes_sweeps_settlement_runs_and_lost_answers_debits_and_pays_out_at_most_once` of payment-service. Three paid payments of one merchant stayed `PAID` with `MERCHANT_NOT_RECONCILED` after every service answered again and the payout run of the next day ended. The seed `10444737606081464451` repeats it.

No money moved twice and none was lost. The payout came late: the hold ended only with the reconciliation on the schedule, an hour unless an operator changes it, and the next run of `pay-merchants-by-batch` then paid. A hold that ended after midnight moved the payout to the next banking day. Release 0.23.0 has the bug.

## Cause

A run asks which merchants are due before it reconciles, and that query leaves out a merchant with an open mismatch. When every merchant that had something to receive was held, the list was empty, so the run ended as `NOTHING_TO_PAY` and never reached the reconciliation that would have ended the hold. When another merchant was due, the run reconciled and nobody saw the difference.

## Fix

A run ends early only when no merchant is due and no merchant is held. Otherwise it reconciles first and then reads again who is due. A run that finds nobody due after that ends as `NOTHING_TO_PAY` and not as `PAID_OUT`.

## Why the checks missed it

A test did catch it. `a_merchant_off_for_one_run_only_is_paid_out_one_run_later` passed with the sender of one payout for each payment. The PR that deleted that sender moved the test to the batches, where it failed, and the test was changed to call the reconciliation itself, under a new name that said so. A test of the refunds got a run more in the same way. The runbook and decision 0068 kept saying that a run releases the payouts itself. The property test needs a payment the sweep gave up on and a held merchant alone, which it rarely draws.

## What changed so it is caught next time

The test asks again that the next run pays, and so do the five tests that break one equation each and the one of the refunds. The order that CI found is a test of its own, `a_merchant_held_by_a_run_is_paid_out_when_no_other_merchant_is_due`, so it no longer waits for a lucky draw.
