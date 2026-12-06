# 0048. A recharge with an unconfirmed rollback is asked again at the bank and held in suspense

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

A recharge whose charge was sent and whose saga then failed is rolled back at the bank. Before this decision the saga sent the rollback five times, stored the wallet change as `ROLLBACK_UNCONFIRMED` and ended. Nobody asked the bank again, the ledger held no line for the amount, and only a log line and, since [#206](https://github.com/chrysaor/jaypay-rs/issues/206), a count said that such a recharge exists. [#207](https://github.com/chrysaor/jaypay-rs/issues/207) asked for three things: that the bank is asked again for a bounded time, that the amount nobody can place is visible in the ledger, and that a recharge still unknown after that time reaches a state a person reviews.

The issue left two points open: how long the bank is asked, and which ledger account holds the amount.

## Options

How long the bank is asked:

- A short window of about an hour.
- About a day, with a delay that doubles.

Where the ledger holds the amount:

- No ledger line, only the status of the wallet change.
- A new account `RECHARGE_SUSPENSE`, one for each recharge.

## Decision

The owner decided both on 2026-12-06.

- The saga starts asking 5 minutes after the rollback became unconfirmed and doubles the delay, 9 asks over about 21 hours. A recharge still unknown 5 minutes after the last ask ends as needing review: `wallet_change.review_needed_at` is set, `jaypay_recharges_needing_review` counts it and `RechargeNeedsReview` fires. A refund the bank refuses needs review at once.
- At the moment the rollback becomes unconfirmed, the ledger records debit `BANK`, credit `RECHARGE_SUSPENSE` of that recharge. When the bank answers that the charge was refunded or never made, the reverse entry is recorded and the wallet change is `FAILED` again. The reconciliation counts the account, `GET /ledger/reconciliation` answers it as `rechargeSuspense`, `jaypay_ledger_clearing_oldest_item_age_seconds{account="RECHARGE_SUSPENSE"}` carries the age of its oldest item, and `RechargeHeldInSuspense` fires after an hour.

The saga asks by sending the rollback again. banking-service answers a rollback by the request id of the charge: `FINISHED` when the charge never succeeded or its refund is confirmed, `UNCONFIRMED` while the bank has not answered, and it refunds a charge once however many rollbacks arrive. A separate endpoint that only reads the state would leave a charge that landed late without a refund.

## What we gave up

- `BANK` is written up while nobody knows whether the money arrived, so the balance of the bank account in the ledger can be higher than the real one until the state is known.
- A recharge can stay unknown for about 21 hours before a person is told to review it. `RechargeRollbackUnconfirmed` and `RechargeHeldInSuspense` fire earlier.
- `rechargeSuspense` is a field the Java service of 0.9.0 does not answer. It comes after the fields of the Java record.
- Nothing settles a recharge that needs review yet. The operator's action is [#33](https://github.com/chrysaor/jaypay-rs/issues/33).

## When to decide again

- When a real bank is connected and its time to confirm a transfer is known, the 21 hours and the 5 minutes are set from it.
- When the operator can settle a recharge that needs review, the entry that closes the suspense account for a charge that was not refunded is decided with it.

## Links

- [#207](https://github.com/chrysaor/jaypay-rs/issues/207)
- [#206](https://github.com/chrysaor/jaypay-rs/issues/206)
- [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md)
