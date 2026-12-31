# 0245. Release unresolved usage on a proven cancellation

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The simulated bank can confirm that a processing transfer was cancelled before money moved and cannot execute later. The ledger previously used this evidence only in tests. Time passing, an unanswered inquiry, a refusal or a staff decision cannot establish that final result.

## Options

Leaving the reservation unresolved indefinitely blocks capacity even after a final cancellation. Reusing the movement queue would let an older worker interpret a cancellation as a movement. A separate delivery record lets the ledger verify the original grant and retry the same evidence without another payment.

## Decision

Banking stores a cancellation delivery with the observed result. It checks the original attempt, registered account, company source, amount, currency, transaction number and control versions. It requires a final cancellation without movement or possible late payment. The worker checks for conflicting evidence before delivery and again on acknowledgement. It also rechecks acknowledged cancellations.

Only a verified direct banking-service caller may present a [cancellation receipt](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutscancellations). The ledger locks the KRW budget and then the payout obligation. It matches the original live obligation and reservation, checks for conflicts and stores the verified revision with the cancellation. The first commit releases unresolved count and amount for both scopes. It neither restores the original round nor grants another transfer. An unverified older record continues to count as unresolved.

## What we gave up

Banking and the ledger commit separately. Late contradictory evidence can arrive after capacity was used elsewhere. A hold counts the reservation again when the ledger commits it. A lost acknowledgement can cause another delivery. The [cutover procedure](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md) keeps the switches off and limits at zero. No new cancellation request or bank behavior is introduced.

## When to decide again

Review before connecting a real bank, changing its finality rules or enabling the payout path.

## Links

- [Remaining payout connections](https://github.com/chrysaor/jaypay-rs/issues/995)
- [Recovery and cancellation](archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md)
- [Late evidence](archive/0.22.0/0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md)
