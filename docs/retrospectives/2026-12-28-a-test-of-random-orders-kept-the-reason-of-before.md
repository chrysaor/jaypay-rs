# A test of random orders kept the reason of before

## What happened

CI of [#1116](https://github.com/chrysaor/jaypay-rs/pull/1116) failed in `any_order_of_payments_repeats_crashes_sweeps_settlement_runs_and_lost_answers_debits_and_pays_out_at_most_once`. The pull request does not touch what the test found. The change that did, [#1110](https://github.com/chrysaor/jaypay-rs/pull/1110), was on `main` already and had passed.

## Cause

The order was: the bank does not answer, a payout is sent, and its merchant is switched off. The bank holds no transfer of that payout, so asking it never ends the payout. Since decision [0283](../decisions/archive/0.23.0/0283-only-a-merchant-that-was-admitted-and-is-switched-on-is-paid-out.md) such a payment is listed as `PAYOUT_UNCONFIRMED`, because its payout was sent, and no longer as `MERCHANT_SWITCHED_OFF`. The decision names the case. The test still asked for the reason of before.

## Fix

For a merchant that is switched off, the test asks for `PAYOUT_UNCONFIRMED` when the last attempt is `UNCONFIRMED` and the bank holds no transfer of its key. When the bank holds one, the payment has to end as it had to before.

## Why the checks missed it

The test draws 128 orders for each run, and none of those drawn for #1110 had these three steps in this order. The tests of #1110 cover the case by itself, and nobody looked for the older test that states the same rule for every order.

## What changed so it is caught next time

The seed of the failed run passes now. A change of the reason a payment waits for has to change `orders_of_events.rs` too, and that test runs with several seeds before the push.

## The same gap in the next state

The tests before the push of [#1088](https://github.com/chrysaor/jaypay-rs/issues/1088) drew the same order with one more step: the bank stayed silent for longer than `PAYOUT_UNANSWERED_REVIEW_SECONDS`, so the payout was `NEEDS_REVIEW` when the merchant was switched off, and the payment was listed as `PAYOUT_NEEDS_REVIEW`. The service was right, and the fix above had named `UNCONFIRMED` only. The test now asks for the reason of each of the two states a sent payout can wait in without a transfer at the bank. A fix of an expected reason goes through every state of the attempt, not only the one that was drawn.
