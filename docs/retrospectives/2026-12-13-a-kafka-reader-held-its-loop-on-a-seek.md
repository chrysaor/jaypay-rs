# A Kafka reader held its loop on a seek

## What happened

The local review of the fix of [#570](https://github.com/chrysaor/jaypay-rs/issues/570) on 2026-12-13 found that the loop of a Kafka reader could still stop taking rebalances, [#576](https://github.com/chrysaor/jaypay-rs/issues/576). No instance was seen in that state. Two later reviews of the same fix added three more ways a reader could stop reading a partition without anything telling it.

## Cause

- `read_the_topic` in `backend/libs/common/src/consumer.rs` sought back to a record that came outside the queue of its partition, and retried the seek with a wait of up to 30 seconds, without taking anything from the queue of the client in between. The assignment of a rejoin waited behind it, as the errors did in #570. The seek sent the record back to the main queue when the partition was never split, so the loop could repeat.
- A failed rebalance stopped the reading of every partition. With `cooperative-sticky` the next assignment gives only the partitions added, so a partition the group left with the member was not read again until the process restarted.
- `Consumer::stop` could drain the readers between the check of `stopped` in `start_reading` and the insertion of its reader, which then ran after the consumer stopped.
- `kafka_consumer_partitions_read` changed only in the rebalance callbacks, so a held loop kept its last count and `KafkaGroupReadsNoPartition` stayed quiet.

## Fix

- A record outside the queue of its partition starts the reading of that partition again: the task before it ends, the queue is split again and the new task seeks to the lowest record not handled before it reads. More such records while it waits only lower that offset. The loop waits on no call to Kafka.
- The local reviews changed the first two versions before the push. The first sought from a task of its own, so a run of such records could move the partition past the lower ones, and a partition kept across a reassignment was never split again. The second split the queue again before the task before it ended, whose queue then turned off the wakeup of the new one when it dropped, started a task for every record of a run, and compared with the assignment only after 10 seconds without any event, which a run of errors never gives. The third found that a task that ended went on after its record, that a record was dropped when the client could not say its assignment, and that a record handled already restarted the partition. Skipping such a record lost records when Kafka used their offsets again, so the reader goes back to the lowest offset and handles some twice.
- A verification of the concurrency after the reviews found that the comparison with the assignment took the lock of the offsets being handled twice, which would stop the loop for good once a task ended after a record. The record being handled is now kept to go back to wherever a running task is replaced. The queue of a partition is now split when the group is about to give it, before its fetch starts, so its records no longer reach the main queue, and the start of the reading again is left for a record that still does.
- After each rebalance, and every 10 seconds whatever the client answers, the reader compares the partitions it reads with the assignment of the client, starts the missing ones and stops the others. A failed rebalance stops nothing by itself.
- `start_reading` checks `stopped` while it holds the map of the readers.
- `kafka_consumer_loop_turned_seconds` gives the time of the last turn of the loop, and `KafkaReaderLoopStopped` fires when it has not moved for two minutes.
- `the_loop_of_a_reader_keeps_turning_while_kafka_cannot_be_reached` stops the broker for 25 seconds and checks that the loop turned and that the reader reads after Kafka is back. `two_members_read_every_partition_again_after_kafka_was_away_longer_than_a_session` stops it for longer than a session under two members.

## Why the checks missed it

The tests stopped the broker under a reader, but none sent a record to the main queue, which needs a fetch that starts before the queue of its partition is split. The new tests do not make that happen either: before the fix the first failed only because the series did not exist, and the second passed. The path of a stray record and of a failed rebalance is covered by the comparison with the assignment, which runs whatever brought the reader there, and by the alert, not by a test that reproduces it.

## What changed so it is caught next time

The loop of every reader serves the time of its turn, and an alert reads it, so a loop held by anything shows within minutes in place of a count that looks right. The alert is tested by `promtool` in `alerts.test.yml`.
