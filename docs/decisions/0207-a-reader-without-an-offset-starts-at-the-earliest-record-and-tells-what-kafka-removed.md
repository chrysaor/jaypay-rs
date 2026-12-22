# 0207. A reader without an offset starts at the earliest record and tells what Kafka removed

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

Decision [0114](archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) moved the offsets of the readers to Kafka and kept the table `kafka_consumer_offset` for one release. A partition without an offset in its group still started at the offset of that table. Nothing has written it since 0.17.0, so its offsets are old and prove nothing about a group that lost its state later.

[#837](https://github.com/chrysaor/jaypay-rs/issues/837) asks for a recovery rule before the fallback goes. A reader cannot tell a new partition from one whose offset was lost. It must not skip a record silently or apply a financial effect twice.

Every reader takes a record again without a second effect for as long as Kafka can hand it again. The brokers are configured with `KAFKA_LOG_RETENTION_HOURS` 168. Kafka removes a segment once its newest record is that old and starts a new one after 7 days, so a record can stay for about 14 days.

| Reader | What drops the repeat | How long it is kept |
| --- | --- | --- |
| money-query-service | The message id in `outlast_inbox`, written in the transaction that adds to the totals, and the row of `recharge_waiting_for_address` | 30 days after the record was taken, and the row for good |
| wallet-service | The event id in `outlast_inbox`, and the stage of the top-up, which moves only when it waits for that step | 30 days after the record was taken |
| event-flow-service | The unique key of `flow_step`, which keeps the first copy | 30 days after the newest step of the flow |

## Options

1. Keep the offsets of the table as the fallback.
2. Start at the earliest record, and warn when Kafka had removed records the group has no proof of having read.
3. Hold a partition without an offset until a person confirms where it starts, with a table of the partitions each group is known to read.

## Decision

Option 2. The reader asks Kafka for the offset of the group and the earliest record when it starts a partition.

- When Kafka still holds the first record of the partition, reading from it misses nothing, whether the partition is new or its offset was lost.
- When the group has no offset, or one that Kafka no longer holds, reading starts at the earliest record left.
- When the offset of the group is past the end of the partition, as after a topic was made again, the reader commits the earliest offset first. The client never commits an offset below the one it read from Kafka, so the group would otherwise keep the offset past the end, and a later start could skip the records that fill the partition up to it.
- When records before the earliest one were removed and the offset of the group does not cover them, the reader warns, counts the start and `KafkaRecordsRemovedUnread` fires.

The table stays in both databases for this release and is dropped in a later one. 0.21.0 still reads it, and starts without it too.

## What we gave up

- The reader does not stop at a gap. A held partition would keep the records behind it waiting while they approach the end of their own retention, and would not bring the removed ones back.
- The alert cannot tell a new group on an old topic from a lost offset. A person decides that.
- A database restored to a time before the offsets of its group is not found by this check.

## When to decide again

- When a reader is added whose effect a repeat would apply twice.
- When a broker keeps records for as long as an inbox keeps their ids.

## Links

- [#837](https://github.com/chrysaor/jaypay-rs/issues/837)
- [0022](archive/0.11.0/0022-ended-sagas-and-handled-messages-are-kept-30-days.md)
