# 0158. A pending close of a payment is the time it was asked, on the payment

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Since [#656](https://github.com/chrysaor/jaypay-rs/issues/656), a repeated request of a payment in review answers 409 `PAYMENT_BEING_CLOSED` while the last `RETRY` or `CLOSE` row of `review_action` is a `CLOSE`. The owner pointed out on 2026-12-15 that this lets the audit trail drive business logic: the payment row alone does not say whether a close is pending, and the order and the retention of the history decide what a request of the customer does. A late answer of an earlier close also writes a `CLOSE` row after a retry and blocks the payment again. The owner compared three ways in a review and chose one, [#666](https://github.com/chrysaor/jaypay-rs/issues/666).

## Options

1. Keep reading the last action of `review_action`.
2. A new status `CLOSING` of the payment.
3. A column `payment.close_requested_at`.

1 needs no change of the schema and nothing to keep in step, but the payment row cannot answer alone. 2 names the close as a transition of the state, but checkout, refunds, the sums of settlement, the Reviews list and the API all change with it, and the previous release cannot read the status. 3 keeps the status, lets the payment row answer and lets the wait of a close be measured, at the cost of filling the old rows and of writing the time and the audit row in one transaction.

The owner chose 3.

## Decision

- `payment.close_requested_at` is the time the first close of a payment was asked. The status stays `REQUESTED` while the close waits for money-service.
- The start of a close sets it, if it is empty, in the transaction that writes the `STARTED` row under the lock of the payment. A retry clears it in the transaction of its row. Every change of the status out of `REQUESTED` clears it, whether a close or a repeated request or the sweep ends the payment, so a payment that a debit paid while a close was starting keeps none. Each of these updates is conditional on `REQUESTED`, so a finished payment never keeps the time; no index or count of finished payments watches it, because an index built with the column would hold the lock of the `ALTER TABLE` while it reads the table, and one built concurrently deadlocks with the advisory lock of the instances that migrate at once. Nothing else sets it, so a late answer of an earlier close does not.
- `review_action` stays the record of who did what and why.
- The change goes in four steps, from the review of the owner: the column is added and written while the decision still reads `review_action`, because the previous release runs beside this one and does not write it; once the previous release is gone, the pending closes it started are filled in service code under the lock of the row, never over a newer decision; the repeated request, the checkout approval and the sweep then read the column, once no payment in review has the two rules disagree; and a late answer of an earlier close no longer undoes a newer retry.
- The gauge `jaypay_payment_close_rules_disagree` counts the payments in review where the two rules disagree, so the switch waits until it stays at 0 apart from the late answers that the column is meant to ignore.

## What we gave up

- Until the switch, the column is written and not read, and the history still decides.
- None of the three options removes the race of a debit that passed its check before the close was written: money-service decides which of the debit and the void commits first. Stopping every later debit is [#664](https://github.com/chrysaor/jaypay-rs/issues/664).

## When to decide again

When the merchant or the customer has to see that a payment is being closed and the actions allowed at that step become part of the API, which is when the review of the owner would choose `CLOSING`.

## Links

- [#666](https://github.com/chrysaor/jaypay-rs/issues/666)
- [#656](https://github.com/chrysaor/jaypay-rs/issues/656)
