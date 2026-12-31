# 0286. payment-service reads that the ledger closed a payout and takes it to no sender

## Release

0.23.0 (unreleased)

## Status

accepted, the end of a closed payout in 0.23.0 superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)

## Context

Since [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) `POST /ledger/payouts/outcome` answers a reservation that closed without a movement with `outcome` `REFUSED` or `CANCELLED`. payment-service read a confirmation and a return only, so it took the two as no outcome. Every run then sent the preparation of the closed payout to banking-service again, [0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md), banking-service asked the ledger for a grant, got an inquiry only and asked the bank, for a payout whose end all three services already knew. Nothing was sent twice, and the calls never ended.

A closed payout has no next step in 0.23.0. Sending it again under a new key is designed for 0.24.0. Until then the one thing payment-service can do wrong with it is to send it another way.

## Options

- Store that the payout closed in a new column of `payout_preparation` and leave the row out of the runs. The fact would then be in two services. The ledger takes a closing back when a hold arrives, and the copy of payment-service would not know.
- Take the closed payout out of the claimed preparations so that the settlement starts again for the payment. That is a second transfer for a payout whose first key the bank has a record of, without the checks a new key needs.
- Read the closing from the ledger in every run and store nothing.

## Decision

The third, in line with the design of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073): payment-service gets no column and no migration for it. The owner decided on 2026-12-28 that a refused payout closes in 0.23.0 and is sent again under a new key in 0.24.0 only.

payment-service reads `REFUSED` and `CANCELLED` from the outcome of the ledger as a closing. It takes the answer only when the answer has no `returnNumber` and names the payment, its merchant, the amount of the payout, and the incarnation and the obligation revision of the claim, and only while the payment is `PAID`. An answer that fails one of these, an outcome it does not know, a 409, any other status and no answer are no outcome, as before.

For a payout that closed, a run calls banking-service neither to prepare nor to inquire, on an instance with `PAYMENT_PREPARE_PAYOUTS` on or off and whether the merchant is paid or not, [0283](0283-only-a-merchant-that-was-admitted-and-is-switched-on-is-paid-out.md). The run writes nothing: the claim stays as it is, the payment stays `PAID`, and the settlement of the same run passes the payment by. The old sender cannot take it either, because a payment with a claimed preparation never starts a payout of the old sender, on any instance.

Nothing is remembered between the runs. Every run asks the ledger again, one call for each closed payout. When the ledger took the closing back because a hold arrived, it answers 409, and that run takes the payout to banking-service again as it does for every claimed payout without an outcome.

The payment keeps the reason `PAYOUT_UNCONFIRMED`. The reason of a payment is computed from the rows of payment-service in the lists and in the gauges, and no row says that the payout closed. Showing `PAYOUT_REFUSED` needs that fact in the database of payment-service, which this decision does not add. So `PaidPaymentNotPaidOut` fires for a closed payout after an hour and stays, and it is right that it does: the merchant was not paid and nothing will pay it in this release.

With 0.22.0 in the same environment: payment-service of 0.22.0 does not know the two outcomes, takes them as no outcome and asks banking-service in every run, which the ledger answers with an inquiry only, so nothing is sent. Both versions can run beside each other on the same rows, because this release stores nothing new.

## What we gave up

- A closed payout costs one call to the ledger in every run, for as long as it stays closed and is not sent again.
- A refused payout shows as `PAYOUT_UNCONFIRMED`, like a payout nobody knows the end of. No screen of payment-service tells the two apart, and the alert does not end by itself.
- A payout the ledger closed is not looked at by banking-service on behalf of payment-service any more. banking-service proves the closing again every 30 seconds by itself, [0285](0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md), and that is what finds a transfer that moved after all.
- The runs log each closed payout at `info` in every run.

## When to decide again

When a refused payout is sent again under a new key in 0.24.0: the new attempt needs a place in payment-service, and that place can carry the reason too. Before that, if the number of closed payouts makes the call of every run or the standing alert a burden.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The outcome](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutsoutcome)
- [Final cancellation or refusal of a reserved payout](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#final-cancellation-or-refusal-of-a-reserved-payout)
