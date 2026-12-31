# 0299. The old payout sender is closed where the bank is written

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

payment-service sends one transfer for each payment through `POST /banking/firmbanking/request`, under a request id that starts with `settlement-`. The batches of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) take its place. A payment that both senders pay leaves twice, so the old sender has to be closed for good before a payment is handed to a batch.

The first plan of the cutover refused the request where it is stored. An outside review showed that this is not enough, and the code agrees: banking-service commits the row, takes a lease and asks the bank in three steps. A worker that took the lease before the closure and sleeps writes the movement of the money after it. A model of ten orders of the two had two where the money left twice.

The owner approved the third plan of the cutover on 2026-12-31. This record is its first part.

## Options

1. Refuse a new request where its row is stored.
2. Refuse where the lease is taken.
3. Refuse in the transaction that writes what the bank did, and where the row is stored.
4. Take the rights on the tables or the route away from the old sender and write nothing in banking-service.

## Decision

Option 3.

- `old_payout_sender_closure` has at most one row. It is written once, with the staff member, the reason and the reference of the evidence, and is never removed. No switch of the environment opens the sender again.
- The simulated bank reads the row in the transaction that writes the movement. A booking of the old sender takes the advisory lock `1073` shared and the closure takes it alone, so the closure waits for every booking under way and a later booking sees the row. The read is a statement of its own after the lock, under `READ COMMITTED`, because a statement keeps the snapshot it had before it waited.
- A new request is refused where it would be stored, under the same lock, and leaves no row. A closed sender then leaves nothing to recover.
- A transfer that has its answer keeps it. One stored before the closure without an answer is not asked of the bank again and answers the same 403, and the inquiry, the void and the closing as not paid settle it as before.
- The answer is 403 `OLD_PAYOUT_SENDER_CLOSED`. payment-service 0.22.0 records 400 as a refusal of the bank, which would let an operator send a new attempt, and reads every other answer as not confirmed. With 403 a payment keeps one attempt that stays `UNCONFIRMED` and is asked about on every run. A test of payment-service holds this.
- A payout of the old sender is known by its request id. The route has one caller for these ids and a batch uses `/banking/payout-batches/prepare`.
- The row is counted against: each refusal adds to `refused` and keeps its time and request id, so a sender that still asks is seen without a new alert.

Option 2 was left out because the lease is a time, and a worker that holds it is not stopped by a check before it. Option 4 is needed beside this for a binary that does not know the lock and stays a step of the runbook.

Nothing calls the closure yet. Its command, the reading of every attempt of the old sender before it and the handover of the payments come with the next parts, and the owner approves closing it each time.

## What we gave up

- A binary older than banking migration `0036` is not held by the lock. Its instances are stopped and their sessions ended before the closure.
- With a real bank the check moves to the transaction that records that the request left the building. A request that left before the closure can still land after it, and only the inquiry tells. The simulated bank has no such gap, because it writes the movement itself.
- The closure cannot be undone. A sender closed by mistake is opened by a migration of a later release, not by a person at night.
- The single grant of money-service is not closed here. It lives in another database and gets a part of its own.
- Every payout of the old sender shares one lock. A closure waits for the slowest booking under way, at most its statement timeout.

## When to decide again

When a real bank is connected, or when the old sender and its tables are removed, which ends the need for the row.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-closure-of-the-old-payout-sender), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-closure-of-the-old-sender-at-the-bank), [the answer](../api-contract.md#post-bankingfirmbankingrequest)
