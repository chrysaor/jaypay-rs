# 0307. A payout the old sender never tried is raised with the mark of a handover

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The old sender sets the amount of a payout, records it at the ledger and then writes its first attempt. A payment it stopped at after the amount has no attempt, the verdict `TO_ASK_THE_LEDGER`, and [0306](0306-one-request-of-the-staff-hands-one-payout-of-the-old-sender-over.md) left it out. The third plan of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), approved by the owner on 2026-12-31, puts such a payment up to be recorded by the batches only when it is confirmed that the ledger has no record and no command and the bank has no attempt, never reads a failed read as "nothing", and writes nothing at the ledger.

A batch takes a payment that has a row in `payout_preparation`. The start of the old sender leaves a payment with that row alone.

## Options

1. A table and a route of their own for a raise.
2. The route and the table of the handover, with an empty list of attempts.
3. Insert the row in `payout_preparation` for every such payment in a migration.

## Decision

Option 2. `POST /payment/old-payouts/{paymentId}/handover` raises a payment that is `PAID`, has an amount to send above zero, no attempt and no `payout_posted_at`.

- The row in `old_payout_handover` is written first, with no attempts, under the row lock of the payment. Payment migration `0075` lets the list be empty. From then on no attempt is written for the payment, as for a handover, [0305](0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md).
- The bank is asked about `settlement-<paymentId>`, the request id the first attempt would have had. A transfer that moved ends the row as refused, `OLD_TRANSFER_MOVED`.
- The ledger is asked with `GET /ledger/payout-batches/recorded/{paymentId}`. Anything it holds ends the row as refused, `LEDGER_HOLDS_THE_PAYOUT`. An open single grant, payouts that are not stopped and no answer leave the row asked.
- Then one statement sets `handed_over_at` and inserts the row in `payout_preparation`. `payout_posted_at` stays empty, so the batches record the payout once the stop is lifted. The answer is `RAISED`.
- A payment without an attempt whose `payout_posted_at` is set keeps the answer 409 with `TO_ASK_THE_LEDGER`: payment-service believes that the ledger recorded it, the ledger takes a handover only with attempts, and a person decides.

Option 1 repeats the mark, its lock and its three states for a row that differs in one column. Option 3 has no evidence from the bank or the ledger and cannot be refused for one payment.

## What we gave up

- One table holds two things, and the empty list of attempts is what tells them apart.
- The read of the ledger and the raise are not one transaction. The ledger refuses to record a payout while the payouts of the merchant are stopped, so the answer holds as long as the stop does. A stop that is lifted between the read and the raise while a start of the old sender is still running could record the payout the old way, and the batch would then find it recorded. The runbook raises only while the stop is in force and lifts it only when no row is open.
- A payout of zero that was never tried is not raised. Its path is a later part.

## When to decide again

When a payment with a recorded payout and no attempt has to be handed over, or when the old sender and its tables are removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-paymentold-payoutspaymentidhandover), [the states](../flow-states.md#the-mark-of-a-handover-at-the-payment), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-handover-of-a-payout-at-the-payment)
