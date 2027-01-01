# 0331. The payment of the customer and the payout of the merchant are read apart

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

`payment.payment_status` is `REQUESTED`, `PAID`, `FAILED` or `SETTLED`. `SETTLED` says that the customer paid and that the merchant was paid out. The two part when the bank sends a payout back: the customer still paid, the merchant has nothing, and the column stays `SETTLED`. Readers put `PAID` and `SETTLED` together by hand where they meant the customer, and took `SETTLED` as a movement of the bank where they meant the merchant.

The check of the payments against the ledger had its own reading of a payout, in four types. It did not tell a payment in a batch from one in none, or a payment the offset took whole from one that was settled without a record.

## Options

- Add columns or a table for the payout of each payment. That is a migration and a second place to write, before the readers agree on what the states are.
- Add a new field to the answers. Callers would depend on names that the next steps of [#291](https://github.com/chrysaor/jaypay-rs/issues/291) can still change.
- Read the two apart from the rows that exist, and leave the column, the writes and the answers.

## Decision

The third, step 1 of the plan the owner approved for [#291](https://github.com/chrysaor/jaypay-rs/issues/291).

- `CustomerPayment` comes from the status and nothing else. `PAID` and `SETTLED` are both `Received`.
- `PayoutProgress` comes from the batches, the preparation, the amounts and the old payout of a payment. It replaces the types `PayoutSeen`, `Recorded`, `Transfer` and `Prepared` of the check. The [states and their rows](../flow-states.md#the-payment-and-its-payout-read-apart) are in one table.
- `SETTLED` proves no movement. A settled payment without a batch, an old payout or an offset in the ledger is `Unproven` with its reason.
- `Unproven` decides nothing about money. Which payments a batch takes is chosen by the same statements as before.
- The check judges as before. Two reads that differ only in what the ledger cannot tell, such as a payment that a batch took in between, still count as the same.

## What we gave up

The sums in SQL, the list of a merchant and the choice of the payments of a batch still read the column. They answer the same today, and each would need its own proof and its own query plan. Until they change, the meaning of `SETTLED` has two homes.

Nobody outside the code sees `Unproven` yet: a payment that is settled without a record shows in no list by that name.

## When to decide again

When a payment method is added whose payout is not one of these, or when an answer has to show the payout by itself.

## Links

- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
- `backend/services/payment-service/src/domain/payout_progress.rs`
- `backend/services/payment-service/tests/answers_of_mixed_payments.rs`
