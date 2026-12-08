# The Kafka tests asked for one send that Kafka answered too late

## What happened

A run of the money-service tests on 2026-12-07 failed in `tests/wallet_recharged.rs`. `a_credited_recharge_is_told_on_kafka_keyed_by_its_member_with_the_id_of_its_message` expected `Delivered` from one run of the dispatcher and got `Some(Retrying { attempt: 1, retry_in: 1s })`. Five runs of the test alone and a second run of every money-service test passed. The failing run shared the machine with the workspace tests of another branch.

## Cause

`Producer::send` in `libs/common` gives a send 2 seconds, `SEND_TIMEOUT`, and the first send of a producer spends them on the connection, the metadata of the topic and the record. The test runs the dispatcher once and expects that one send to succeed. When Kafka answers later than 2 seconds, the dispatcher does what it is built to do: it keeps the message, counts the attempt and tries again after a second. The test did not wait for that retry, and printed the outcome without the `last_error` that named the reason.

Each path to `Retrying` was tried on purpose, with a probe that ran one send and printed `last_error`:

| Tried | Result |
| --- | --- |
| A send right after the topic was created | `Delivered` in 25 ms |
| A send before the topic existed | `Delivered` in 146 ms: the broker creates the topic, and a later create answers `TopicAlreadyExists` |
| A send while another client created the topic | `Delivered` in 171 ms |
| Kafka limited to 5% of a CPU | `Delivered` in 1.5 s and 1.7 s |
| Kafka limited to 1% of a CPU | `Retrying { attempt: 1, retry_in: 1s }` after 2.0 s, `last_error` `Could not send a record to jaypay.wallet.recharged: Kafka did not answer within 2s` |
| Kafka paused for 3 seconds | the same outcome and the same `last_error` |

Only a Kafka that answers later than `SEND_TIMEOUT` gives the outcome of the failure. `libs/common/tests/producer.rs` had the same fault: it unwrapped one send.

## Fix

The product is right: a send that times out is retried and the message keeps its id, so a consumer can drop a second copy. The tests are fixed.

- The three tests of `wallet_recharged.rs` run the dispatcher until Kafka takes the message, within the 30 seconds they gave it before, and a failure prints every outcome on the way with its `last_error`. The test transport that stops after the send retries its send the same way.
- A send that timed out can still reach Kafka, so the tests check that every record carries the id of the message and no longer that there is exactly one.
- `producer.rs` sends until Kafka acknowledges and prints the failures when it never does.
- The new test `a_credited_recharge_that_kafka_answers_too_late_is_told_once_kafka_answers` pauses Kafka for 3 seconds during the first send. Written with one run of the dispatcher, it failed with the outcome of the report. With the retries it passes.

## Why the checks missed it

On an idle machine the first send takes 25 ms, far below 2 seconds. Only a Kafka container that is starved for CPU, as when the tests of several services and another worktree run at once, crosses the limit.

## What changed so it is caught next time

A search of the tests for a single send to Kafka found `wallet_recharged.rs` and `producer.rs`. The `first_request.rs` tests of payment-service and remittance-service check that a request does not wait for Kafka and do not need Kafka to answer.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
