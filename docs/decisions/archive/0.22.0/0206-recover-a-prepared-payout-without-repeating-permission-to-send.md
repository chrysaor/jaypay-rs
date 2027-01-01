# 0206. Recover a prepared payout without repeating permission to send

## Release

0.22.0

## Status

The decision remains accepted. [Decision 0272](../0.23.0/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) supersedes the sentence "Only the winning call can receive permission once" and the recovery worker, and lets banking-service update the control revision of an attempt. [Decision 0285](../0.23.0/0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md) replaces the sentence "Keep every bank answer": an answer of the bank is kept whenever it differs from the one before.

## Context

The [two database tests](../../../testing.md#models) join [bank attempts](0204-banking-keeps-the-first-payout-attempt.md) and [reservations](0203-payout-reservations-share-a-durable-budget.md) in isolation. An attempt can survive a refused or failed reservation. A direct reservation cannot detect a bank attempt for the wrong amount. The existing confirmation can also commit between the check for a missing confirmation and a new reservation. These adapters grant no permission.

## Options

1. Send every repeated request to inquiry. A prepared payout can then wait forever without a first grant.
2. Allow a trusted worker to compete for the first grant on the original attempt. Never replay a grant.

## Decision

On 2026-12-23 the owner approved option 2 for implementation with dispatch disabled and limits at zero.

- **Prepared.** Banking records one attempt and never updates or deletes it. Authenticate the service and bind the original payment, ledger obligation, merchant, account registration, net amount, currency and attempt key. An ordinary retry only inquires. A missing lookup alone proves nothing.
- **First grant (P2).** Only a trusted recovery worker may compete for the first grant on the original attempt. It uses the same ledger transaction as the first caller. Serialize the currency budget, control check and obligation in a fixed order shared by competing writers. Under the obligation lock check for confirmation and an earlier grant. Require a current control revision, an open gate and capacity for both count and amount at currency and merchant level. Commit the grant and both charges together. Only the winning call can receive permission once. A conflict or uncertain history goes to an assigned case with a review deadline.
- **Outstanding.** A lost reply, restart, timeout or staff decision never restores capacity or permits a new key. Track a delayed pre-stop grant through inquiry. A stop blocks new grants. It cannot recall a call already authorized.
- **Verified.** Keep every bank answer. Match trusted evidence to the attempt. Confirm each proven movement once under the same obligation lock (P3). Record a return as a separate reversal. Escalate contradictory or multiple movements. Release outstanding usage only on verified movement or proof that nothing moved and execution is impossible. Keep spending for the round.
- **Verification.** Hold new ledger payout entries (P1) and P2 during a deciding reconciliation. Continue inquiries and evidence intake. Advance the round once for a successful verification of the same control generation and revision. A failed run leaves a block. A restore or a clock change starts no round.

## What we gave up

Serialization adds waiting. An uncertain grant can require staff review indefinitely. Neither a staff decision nor a missing bank record can authorize another transfer.

## When to decide again

Before implementation, model the races in the [settlement gate](../../../models/settlement-gate/README.md). Then race recovery against the original caller, confirmation against P2 and verification against a grant on separate connections. Interrupt each commit, delay a grant past a stop and repeat evidence and returns. Reject any second grant, duplicate charge, early round change or missing movement.

In a forward migration remove only the `payout_attempt_is_kept` trigger and its function. Preserve migration 0012 and stored attempt records. The service must preserve the original attempt identity and terms.

Keep new limits at zero and dispatch off. Activation, real bank calls and nonzero amounts each require separate owner approval after #733 and #734. Before activation, deny old senders and confirmations on established connections, require separate authenticated intent for general transfers and measure contention and recovery. On failure stop new grants, preserve evidence and outstanding usage and keep inquiry running. Never reopen an old sender as rollback.

## Links

- [0172](../0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md)
- [#731](https://github.com/chrysaor/jaypay-rs/issues/731), [#732](https://github.com/chrysaor/jaypay-rs/issues/732), [#733](https://github.com/chrysaor/jaypay-rs/issues/733), [#734](https://github.com/chrysaor/jaypay-rs/issues/734)
