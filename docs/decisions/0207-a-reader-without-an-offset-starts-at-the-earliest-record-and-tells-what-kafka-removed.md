# 0207. A reader without an offset starts at the earliest record and tells what Kafka removed

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

Decision [0114](archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) moved the offsets of the readers to Kafka and kept the table `kafka_consumer_offset` for one release. A partition without an offset in its group still started at the offset of that table. Nothing has written it since 0.17.0, so its offsets are old and prove nothing about a group that lost its state later.

[#837](https://github.com/chrysaor/jaypay-rs/issues/837) asks for a recovery rule before the fallback goes. A reader cannot tell a new partition from one whose offset was lost. It must not skip a record silently or apply a financial effect twice.

The note of 2026-12-21 in that issue proposes to start a confirmed new partition at the earliest record, and to hold and alert on an unexplained missing or invalid offset until the restored projection and the replay point are reconciled. It also asks for evidence of the partitions and offsets of the deployed groups before the fallback goes. No deployed group was available to check.

Every reader takes a record again without a second effect for as long as Kafka can hand it again. The brokers are configured with `KAFKA_LOG_RETENTION_HOURS` 168. Kafka removes a segment once its newest record is that old and starts a new one after 7 days, so a record can stay for about 14 days.

| Reader | What drops the repeat | How long it is kept |
| --- | --- | --- |
| money-query-service | The message id in `outlast_inbox`, written in the transaction that adds to the totals, and the row of `recharge_waiting_for_address` | 30 days after the record was taken, and the row for good |
| wallet-service | The event id in `outlast_inbox`, and the stage of the top-up, which moves only when it waits for that step | 30 days after the record was taken |
| event-flow-service | The unique key of `flow_step`, which keeps the first copy | 30 days after the newest step of the flow |

## Options

1. Keep the offsets of the table as the fallback.
2. Start at the earliest record, and warn when Kafka had removed records the group has no proof of having read.
3. Hold a partition whose missing or invalid offset is unexplained, and alert, until a person has reconciled the restored projection and the replay point, as the note in the issue proposes. A reader needs a durable record of the partitions its group is known to read to tell such a partition from a new one.

## Decision

Option 2, which differs from the proposal in the issue: the reader alerts and does not hold. Reading from the earliest record applies no effect twice in any of the three readers. A hold would not bring a removed record back, would keep the records behind it waiting while they approach the end of their own retention, and needs the durable record of option 3. The owner confirmed this choice on 2026-12-23.

The reader asks Kafka for the offset of the group and the earliest record when it starts a partition.

- When Kafka still holds the first record of the partition, reading from it misses nothing, whether the partition is new or its offset was lost.
- When the group has no offset, or one that Kafka no longer holds, reading starts at the earliest record left.
- When the offset of the group is past the end of the partition, as after a topic was made again, the reader commits the earliest offset first. While a reader runs, the client commits no offset below the one the group holds. A reader that was killed would leave the offset past the end, and the next one would skip the records that had filled the partition up to it, see the [retrospective](../retrospectives/2026-12-23-a-kafka-reader-could-skip-records-below-an-offset-past-the-end.md).
- When records before the earliest one were removed and the offset of the group does not cover them, the reader warns, counts the start and `KafkaRecordsRemovedUnread` fires.

The table stays in both databases for this release and is dropped in a later one. 0.21.0 still reads it, and starts without it too.

## What we gave up

- The reader does not stop at a gap, so the read model goes on without the removed records while a person looks at the alert.
- The alert cannot tell a new group on an old topic from a lost offset. A person decides that.
- A database restored to a time before the offsets of its group is not found by this check, so the restore the note in the issue names is still reconciled by hand.
- The end of a partition comes from the broker that answers as its leader. Kafka 4.4.0 refuses the question with `OFFSET_NOT_AVAILABLE` while the high watermark of a new leader is behind the start of its epoch, and the reader asks again. A leader that was replaced and does not know it yet could still answer an end that is too low. The offset of the group would then go back to the earliest record, and the records Kafka holds could be read again, without a second effect. Every environment runs one broker, where no leader is replaced.

## When to decide again

- When a reader is added whose effect a repeat would apply twice.
- When a broker keeps records for as long as an inbox keeps their ids.
- When Kafka runs on more than one broker.

## Links

- [#837](https://github.com/chrysaor/jaypay-rs/issues/837)
- [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md)
