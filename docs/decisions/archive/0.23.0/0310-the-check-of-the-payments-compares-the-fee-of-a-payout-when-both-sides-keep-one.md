# 0310. The check of the payments compares the fee of a payout when both sides keep one

## Release

0.23.0

## Status

accepted

## Context

The check of the payments against the ledger compares the payout of each payment: the merchant, what was owed, what was kept back, what was sent and what the bank did. It did not compare the fee. payment-service keeps it in `payment.payout_fee` and sends it with the payout, and the ledger keeps it in `payout_obligation.fee`. Both columns can be empty: a payment from before the column has none, and the ledger keeps none for a payout it took over from before the obligation kept one.

The third plan of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), approved by the owner on 2026-12-31, asks that the two services are compared payment by payment after the payouts of the old sender were handed over, and that nothing new is built for it: no route, no table, no alert and no change of a schema.

An accepted finding stays accepted only while both of its sides read the same text, see [the states](../../../flow-states.md#check-of-the-payments-against-the-ledger).

## Options

1. A check of its own for the fees, with its own table and alert.
2. The answer of `POST /ledger/payment-records` tells the fee, and the pass compares it wherever both sides keep one. Every side of every finding of a payout names the fee.
3. As 2, and a side names the fee only in a finding of another fee.
4. Compare the fee the payment would keep by its rule, `price - owed`, where the column is empty.

## Decision

Option 3.

- `payout` of the answer has `fee`, read from `payout_obligation` in the transaction that reads the entries, and `null` when there is no row or the row has no fee.
- payment-service reads the column `payout_fee` itself. A fee worked out from other columns is not compared.
- When both keep a fee and the two differ, the payout is a `PAYOUT_DIFFERS`, at every step of the payout and before the order of the steps is judged. A fee that one side does not keep is not compared and is no finding.
- Both sides of that finding end with `, fee <fee>`. A finding of anything else shows no fee.
- A payment-service of this release reads an answer without `fee` as no fee, and one from before ignores the field.
- The sums for each merchant stay with the merchant reconciliation.

Option 1 adds a table and an alert for one number of a row the pass already reads. Option 2 changes the text of every open finding of a payout, and each accepted one would be open again without anything having changed. Option 4 compares a number nobody recorded with one that was.

## What we gave up

- A fee that only one side keeps is not shown as missing. It is visible as `fee: null` in the answer of the ledger and as an empty column of the payment, and no finding names it.
- A payout whose fee differs and whose amounts differ too is one finding, not two.
- The ledger reads one more statement for each question of up to 200 payments.

## When to decide again

When every payout has a fee on both sides, so that a missing one can be a finding, or when the fee of a payout can change after it was recorded.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](../../../api-contract.md#post-ledgerpayment-records), [the states](../../../flow-states.md#check-of-the-payments-against-the-ledger), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-two-checks-after-the-handovers)
