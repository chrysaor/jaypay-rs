# 0285. banking-service delivers a proven refusal and records an answer of the bank only when it changes

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

[0272](0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) decided that a refusal of the bank reaches the ledger as proof that nothing moved and nothing will, and [0284](0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) made the ledger take it. banking-service still queued a delivery only for a cancellation, and a refusal it observed put every delivery of the attempt on hold. A refused payout therefore stayed unresolved for good.

A delivery that the ledger acknowledged is looked at again every 30 seconds, and payment-service asks about every claimed payment in every run. Each of those inquiries wrote one row of `bank_evidence`, because [0206](archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md) says "Keep every bank answer". A delivery that is held by every answer other than a cancellation would also have been held by the answer it carries, the refusal, at the first inquiry after the ledger closed the reservation.

## Options

- Deliver a refusal as soon as the bank says it, without a proof. A bank row that says refused and moved, or one that pays late, would then release the usage of money that left.
- Keep every answer and hold a delivery only on the answers that contradict it. The table then grows with the number of waiting payouts times the number of runs, without an end.
- Prove a refusal as a cancellation is proven, hold a delivery on every answer other than the one it carries, and record an answer only when it differs from the one before.

## Decision

On 2026-12-28 the owner approved the third option, and with it the change of the sentence of 0206.

`payout_cancellation_delivery.outcome` says what a delivery carries, `CANCELLED` or `REFUSED`. An observation of either queues a delivery of that kind in the transaction that records it, under the conditions a cancellation already had: the attempt has the control values of its grant, the bank has a record with a number, and no movement is queued for the key. An attempt has one delivery, and its kind never changes.

A refusal is proven like a cancellation, with the same terms, account, company account, fence and absence of a case, a movement, a return, a correction, an ordinary transfer and a statement line. What differs is the row of the bank and the evidence: the bank decided `REFUSED` with a code, did not cancel, moved nothing and does not pay late, the evidence holds `REFUSED`, holds none of `LANDED`, `CANCELLED` and `REFUSED_BUT_MOVED`, and holds no `NEVER_RECEIVED` or `STILL_PROCESSING` after the refusal. The worker proves it before it sends, again after the ledger acknowledged, and every 30 seconds afterwards. A proof that fails holds the delivery, and the hold is delivered to the ledger, which counts the reservation as unresolved again.

An answer of the bank other than `NO_ANSWER` holds a delivery that carries another answer. The answer a delivery carries does not hold it.

`bank_evidence` gets a row when the answer or the code of the refusal differs from the last row of the attempt, under the lock of the attempt. A repeated answer writes nothing, and everything else it did still happens: the pinned number of a movement is looked at again, a delivery is queued or held. A request whose answer was already the last one succeeds as before. This replaces "Keep every bank answer" of 0206 by "keep an answer of the bank whenever it changes". `CANCELLED`, `NEVER_RECEIVED`, `CANCELLED` stays three rows, so the order in which the answers contradict each other is kept, and the proofs read the same rows as before.

The model `Inquiry` appends an observation that differs from the one before, and its invariant says that the history is the replies with each run of the same answer kept once. The discarded rule that overwrites the last answer still fails, and the witness of a cancellation followed by a movement is still reached.

Migration 0026 of banking-service adds the column without a default, writes `CANCELLED` into every row there is, because nothing else was queued until now, and sets `NOT NULL` and the check in the same file. banking-service 0.22.0 has no such table: it was added after that release, so the previous release neither reads nor writes it.

Nothing new moves money. A delivery is queued only where an answer is recorded, which is behind `BANKING_PREPARE_PAYOUTS`, and the worker delivers closings only with `BANKING_SIMULATE_PAYOUTS`. Both stay off by default, and the limits stay at zero.

## What we gave up

- How often and when the bank was asked is no longer in a table. The request log has it.
- A banking-service built from `main` before this change cannot queue a cancellation on the new schema: its transaction fails and the request answers 503 until the instance is replaced. No release contains it.
- A delivery that was acknowledged is still proven again every 30 seconds for as long as its row exists. Whether a closing ever stops being looked at is decided with the next sending of a refused payout, in 0.24.0.
- The registration of the account that the bank refused is not changed, closed or marked by this. A registration is written by its own route only, as [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md) and [0278](0278-banking-service-chooses-the-account-of-a-payout.md) decide, and the merchant registers another account to be paid elsewhere.

## When to decide again

Before a real bank is connected. A refusal of a real bank is final only when its contract says that the same request id can never be executed afterwards, and only such a refusal may be queued. Decide again also when a refused payout is sent under a new key, and when the request log is not enough to say when the bank was asked.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [Final cancellation or refusal of a reserved payout](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#final-cancellation-or-refusal-of-a-reserved-payout)
- [The model `Inquiry`](../models/settlement-gate/README.md)
