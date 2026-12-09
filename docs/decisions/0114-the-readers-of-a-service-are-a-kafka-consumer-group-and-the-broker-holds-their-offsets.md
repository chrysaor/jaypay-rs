# 0114. The readers of a service are a Kafka consumer group, and the broker holds their offsets

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

money-query-service and event-flow-service read Kafka with the consumer of `backend/libs/common/src/consumer.rs`. Decisions [0006](archive/0001-0050/0006-kafka-consumer-on-rskafka-with-offsets-in-postgres.md) and [0014](archive/0001-0050/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) put the offsets in the table `kafka_consumer_offset` of each service and used no consumer group, because the client `rskafka` has none. Every instance read every partition, so a second replica handled every record once more and the inbox or the unique key dropped the repeat.

[#69](https://github.com/chrysaor/jaypay-rs/issues/69) asks that a second replica takes part of the work instead of repeating all of it.

## Options

- A lease for each partition in PostgreSQL, with `rskafka` as before.
- A Kafka consumer group, which needs another client.
- Staying at one replica.

## Decision

- The owner chose the consumer group, the client `rdkafka`, and the offsets in the broker, on 2026-12-09.
- The group is named after the service, as before. The broker gives each partition to one instance, with the cooperative sticky assignment, and takes the partitions of an instance it has not heard from for 10 seconds.
- The consumer keeps the offset of a record once its handler took it or it was parked. The client commits what was kept every second and when a partition is given away.
- A parked record is inserted first and its offset is kept after it. A record that comes again finds its row and adds none. This replaces the one transaction of decision [0106](0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md), which the offset in PostgreSQL made possible.
- The owner keeps the table `kafka_consumer_offset` for one release. A partition without an offset in the group starts at the offset of that table, so the first start of this release goes on where the release before stopped. The table is not written any more.
- Each partition has a reader of its own, as before, so a record that waits does not hold the other partitions.
- A handler that panics is answered like one that asks for the record later, so the record is parked at the eighth try. Before, the partition was read again without an end.
- The build image installs `bash`, `g++` and `make`, because `rdkafka` builds the C library `librdkafka`. The binary stays statically linked and the runtime image is unchanged.
- The services still write with `rskafka`. This decision covers the readers.

## What we gave up

- The offset and the row of a handler or of a parked record are no longer in one database. The reader was at least once before and stays so.
- The release before, started again on this schema, reads from the offsets its table held when this release started, and its handlers drop the repeats.
- A group of the same name that Kafka still holds from the Java services wins over the table, and the records since its offset are handled again.
- A reader that is stopped in the middle of a record, when its partition moves, leaves that record to the new owner.
- A C library and its build tools in the build image, a longer build and a larger binary. The pull request gives the numbers.
- Two Kafka clients in a service that reads and writes.

## When to decide again

- When the writers move to `rdkafka`, or `rskafka` gets consumer groups.
- When Kafka is reached over TLS or with IAM, which adds OpenSSL to the build of the client.
- With the removal of `kafka_consumer_offset` in the release after this one.

## Links

- [#69](https://github.com/chrysaor/jaypay-rs/issues/69)
