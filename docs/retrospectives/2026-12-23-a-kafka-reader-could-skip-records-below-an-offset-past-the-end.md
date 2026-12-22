# A Kafka reader could skip records below an offset past the end

## What happened

A new test for [#837](https://github.com/chrysaor/jaypay-rs/issues/837) on 2026-12-23 gave a consumer group the offset 1000 on a partition that ended at 3. The reader started at the earliest record and handled what was there, and the group still held 1000 after 30 seconds.

A run by hand showed what that leads to. A partition held three records and the group held the offset 5. A reader handled the three and was killed. Four more records came. The next reader started at 5 and never handled the records at 3 and 4. The reader had no log line for that case.

There is no evidence that this happened in a deployed environment. None was available to check. An offset past the end needs a partition that lost records or was made again while its group stayed.

## Cause

- `auto.offset.reset` moves the position of the reader to the earliest record and leaves the offset of the group as it is.
- `librdkafka` leaves an offset out of a commit when it is not above the last one it knows as committed, `rd_kafka_offset_commit` and `rd_kafka_topic_partition_list_set_offsets`. While the reader ran, every offset it kept was below the invalid one.
- A reader that was stopped in order did commit the lower offset, in a run of the same case, so only one that ended without closing left the invalid offset behind.

The reader has used this client since decision [0114](../decisions/archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md), so 0.17.0 to 0.21.0 carry it.

## Fix

When a reader starts a partition and the offset of the group is past its end, it commits the earliest offset before it handles a record. The client then commits every offset after it. The run by hand with the fix showed the offset 3 before the reader was killed, and the next reader handled all four records.

## Why the checks missed it

The test of an offset that Kafka no longer holds put 1000 into the table `kafka_consumer_offset`. The group itself had no offset, so the client had nothing to compare with and committed. No test gave the group an offset past the end.

## What changed so it is caught next time

`starts_again_at_the_earliest_record_when_the_offset_of_the_group_is_past_the_end` in `backend/libs/common/tests/consumer.rs` commits the offset to the group and waits, while the reader runs, until the group holds the right one. It failed before the fix.
