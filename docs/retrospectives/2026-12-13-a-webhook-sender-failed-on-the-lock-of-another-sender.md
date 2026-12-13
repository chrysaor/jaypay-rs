# A webhook sender failed on the lock of another sender

## What happened

On 2026-12-13 a full local run of the tests of payment-service failed `two_senders_that_pick_at_once_take_a_delivery_only_once` once, [#590](https://github.com/chrysaor/jaypay-rs/issues/590). One of the two senders that claimed at the same moment got `StoreFailed`. Ten more runs of the test alone passed, and so did twelve runs beside a second suite that loaded the machine.

## Cause

`claim_webhook_deliveries` in `backend/services/payment-service/src/adapter/persistence/webhooks.rs` chose the deliveries in a subquery and took them with a plain `UPDATE`. The second sender chose the same row from its snapshot and then waited on the row lock of the first, which holds it until its statement commits. Each connection of the pool sets `lock_timeout` to one second. When the machine was busy enough that the first statement and its commit took longer, Postgres cancelled the second with `55P03`, and the claim answered `StoreFailed`. A transaction that holds the only delivery for 1.5 seconds reproduces it every time: `canceling statement due to lock timeout ... while updating tuple (0,1) in relation "webhook_delivery"`.

No delivery was lost or sent twice. The loop skipped that tick and claimed again on the next. But the tick was lost, the store failure was logged and the lock-timeout counter of the pool rose, which is what an operator reads as a database under strain.

## Fix

- The claim locks the endpoints of its candidates with `FOR NO KEY UPDATE OF e SKIP LOCKED`, so a second sender skips an endpoint that another sender is claiming and answers at once.
- It locks the endpoint and not the delivery alone: a sender that skipped only the locked delivery could take the next delivery of the same endpoint before the first lease is committed, and two deliveries of one endpoint would be in flight.
- `a_sender_skips_a_delivery_another_sender_holds_and_answers_at_once` holds the delivery and its endpoint as a claiming sender does, and checks that a claim answers within half a second with nothing, and takes the delivery once the hold ends. It failed with `StoreFailed` before the fix and passed 5 of 5 runs after it.

## Why the checks missed it

The test of two senders runs both claims at once, and on an idle machine the first statement commits well within the lock timeout, so the second only waited and then found the row leased. Whether the wait passed one second depended on the load of the machine, and the test never held a lock for that long.

## What changed so it is caught next time

The new test holds the lock for as long as it needs, so the wait no longer depends on the load. The test of two senders stays, for the rule that a delivery is taken once.

## What an operator does with a cluster that ran the code

Nothing has to be repaired. A `The payment store failed` from the webhook sender with a rise of the lock timeouts of payment-service, and no other failure, was two senders meeting.
