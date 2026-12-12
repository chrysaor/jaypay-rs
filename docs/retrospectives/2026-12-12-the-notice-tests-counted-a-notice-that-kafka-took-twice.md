# The notice tests counted a notice that Kafka took twice

## What happened

A full run of the money-service tests on 2026-12-12 failed in `tests/recharge_notices.rs` while a local stack ran on the same Docker host. `a_process_that_stopped_while_it_held_a_part_is_taken_over_and_no_notice_is_lost_or_out_of_order` found the notices of the first two recharges three times on the topic and expected two. `recharges_credited_by_the_release_before_and_by_this_one_in_turn_are_each_told_once` found one notice twice. Two full runs on an idle host had passed.

## Cause

The cause is the one of [The Kafka tests asked for one send that Kafka answered too late](2026-12-07-the-kafka-tests-asked-for-one-send-that-kafka-answered-too-late.md). `Producer::send` and `Producer::send_all` in `libs/common` give Kafka `SEND_TIMEOUT`, 2 seconds. When Kafka writes the records and answers later, the send counts as failed, and the runner of a part or the outbox relay sends the records again with the same event id. The notices are delivered at least once by design, and money-query-service drops a repeat by its event id. The tests compared the topic with an exact list.

Set to 15 ms on purpose, `SEND_TIMEOUT` made all 7 tests of `recharge_notices.rs` fail with every notice on the topic twice.

## Fix

The product is right. The tests are fixed.

- A notice counts once by its event id, and a repeat must be the same record as its first copy. The order of the notices of one member is checked by their first appearance.
- The test of the process that stopped still checks that the process that took the part over sent again what the stopped one held, and checks it as at least twice.
- With `SEND_TIMEOUT` at 15 ms, the 6 tests of the runners pass with the repeats. The test of the release before also runs the outbox relay, which does not deliver under such a timeout. With 100 ms, all 7 pass in three runs, and with 2 seconds in five runs on a host that runs a local stack.

## Why the checks missed it

The search for exact counts after the retrospective of 2026-12-07 covered the tests that existed then. `recharge_notices.rs` came on 2026-12-11 with the relay of the notices in four parts, and asserted exact lists again.

## What changed so it is caught next time

A search of the backend tests for a read of a Kafka topic finds `wallet_recharged.rs`, `ledger_facts.rs` and `recharge_notices.rs`. The first two already count by the id of the message.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
