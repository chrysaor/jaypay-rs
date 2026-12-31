# 0302. A payout of the old sender is judged by all its attempts

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) takes over the payouts that the old sender, one transfer for each payment, started and did not finish. The follow-up of the old sender reads the last attempt of a payment only, which is enough to decide whether a new attempt may be sent. It is not enough to decide that no money left: an earlier attempt can be open, or closed by a person before the bank answered, while a later one was refused.

The third plan of the cutover, approved by the owner on 2026-12-31, gives the order of the verdict: stop when an attempt is unknown or money moved more than once, end the old way when money moved exactly once, hand over when one or more attempts were all proved not sent, and ask the ledger when there is no attempt.

## Options

1. Decide in the SQL of each step of the cutover.
2. One function of the domain that takes every attempt of a payment and answers one verdict, used by the preview and later by the cutover.

## Decision

Option 2.

- `OldPayout::judged` takes the attempts of one payment. What an attempt proves is decided by a match over every `PayoutStatus`, so a new state does not compile until someone decides what it proves. A state read from the database that this version does not know proves nothing.
- `CLOSED_AS_NOT_PAID` proves that nothing was sent only once the bank answered. Settlement already refuses a new attempt after a payout that a person closed while the bank was silent, and this is the same rule.
- The order is the one of the plan. An unknown attempt wins over everything, also over money that moved twice, because the unknown one can be a third movement.
- An empty list is its own verdict, `TO_ASK_THE_LEDGER`, and is never "all proved not sent".
- The preview reads a payment that is `PAID` with a payout amount, and also a payment in any other state that has an attempt that proves nothing. A refund does not make an open transfer of the old sender harmless.
- The verdict is derived on each read and stored nowhere. The first user is `GET /payment/old-payouts/preview`, which changes nothing.

Option 1 would repeat the list of states in each query, and the preview and the cutover could then disagree.

## What we gave up

- The preview judges by the rows of payment-service alone. That a payout is handed over or put up to be recorded is decided for good only after the closure, against the ledger and the bank, in a later part.

## When to decide again

When the old sender and its tables are removed.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-verdict-on-a-payout-of-the-old-sender), [the route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#get-paymentold-payoutspreview), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-preview-of-the-payouts-of-the-old-sender)
