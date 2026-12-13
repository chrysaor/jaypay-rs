# A webhook sender failed on the lock of another sender

## What happened

On 2026-12-13 a full local run of the tests of payment-service failed `two_senders_that_pick_at_once_take_a_delivery_only_once` once, [#590](https://github.com/chrysaor/jaypay-rs/issues/590). One of the two senders that claimed at the same moment got `StoreFailed`. Ten more runs of the test alone passed, and so did twelve runs beside a second suite that loaded the machine.

## Cause

`claim_webhook_deliveries` in `backend/services/payment-service/src/adapter/persistence/webhooks.rs` chose the deliveries in a subquery and took them with a plain `UPDATE`. The second sender chose the same row from its snapshot and then waited on the row lock of the first, which holds it until its statement commits. Each connection of the pool sets `lock_timeout` to one second. When the machine was busy enough that the first statement and its commit took longer, Postgres cancelled the second with `55P03`, and the claim answered `StoreFailed`. A transaction that holds the only delivery for 1.5 seconds reproduces it every time: `canceling statement due to lock timeout ... while updating tuple (0,1) in relation "webhook_delivery"`.

No delivery was lost or sent twice. The loop skipped that tick and claimed again on the next. But the tick was lost, the store failure was logged and the lock-timeout counter of the pool rose, which is what an operator reads as a database under strain.

## Fix

- The claim runs two commands in one short transaction. The first chooses the first due delivery of each endpoint and locks the endpoints of the first `limit` of them with `FOR NO KEY UPDATE OF e SKIP LOCKED`, so a second sender skips an endpoint another sender is claiming and takes the next one. The second command, with a new snapshot, checks again that no lease of the endpoint is active, locks the chosen deliveries with `SKIP LOCKED` and leases them. The transaction commits before any request is sent.
- The two commands are not one: a single statement keeps the snapshot it took before it locked the endpoint, and can lease a second delivery of an endpoint whose first delivery another sender leased and committed in between.
- The update of the claim checks `next_attempt_at` again. A claim that waited on a delivery whose attempt was being recorded took it as soon as the recorder committed a retry thirty seconds later, before that time.
- The cleanup of exhausted leases before the claim fails at most 100 deliveries a claim and skips the ones another session holds.
- A first version locked the endpoint of every due delivery inside one statement. A local review found that it locked far more endpoints than it claimed, so two senders took no more than one, and a rotation of a signing secret could wait on it. A review of the SQL by the owner showed the snapshot and the early retry, and its harness reproduced each case on PostgreSQL 18.7.
- `a_sender_skips_a_delivery_another_sender_holds_and_answers_at_once` holds a delivery and its endpoint as a claiming sender does and checks that a claim answers within half a second with nothing, then takes it once the hold ends. `a_sender_that_meets_a_retry_being_recorded_leaves_it_to_its_next_attempt` commits a retry while a claim waits and checks that the claim leaves it. Both failed before the fix and passed 5 of 5 runs after it.

## Why the checks missed it

The test of two senders runs both claims at once, and on an idle machine the first statement commits well within the lock timeout, so the second only waited and then found the row leased. Whether the wait passed one second depended on the load of the machine, and the test never held a lock for that long.

## What changed so it is caught next time

The new tests hold the lock for as long as they need, so the wait no longer depends on the load. The case of two snapshots needs a pause inside a statement and has no test in the suite; it was checked with the harness of the review. The test of two senders stays, for the rule that a delivery is taken once.

## What an operator does with a cluster that ran the code

Nothing has to be repaired. A `The payment store failed` from the webhook sender with a rise of the lock timeouts of payment-service, and no other failure, was two senders meeting.
