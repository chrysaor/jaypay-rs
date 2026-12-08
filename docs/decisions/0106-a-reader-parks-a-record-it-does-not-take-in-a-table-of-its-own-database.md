# 0106. A reader parks a record it does not take in a table of its own database

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

money-query-service and event-flow-service read Kafka with the consumer of `backend/libs/common/src/consumer.rs`, which keeps the offset of each partition in the table `kafka_consumer_offset` of the service. A record that was not JSON, that lacked a value, or that PostgreSQL refused was logged and counted as handled, and nothing in a database said so. A handler that asked for the record again got it without an end.

The owner set a rule on 2026-12-06: whatever was not processed is recorded in the database and has a way to be seen. [#221](https://github.com/chrysaor/jaypay-rs/issues/221) asks that such a record is parked, counted, alerted on and listed with an action to process it again, and names two places to park it: a table in the database of the reader, or a dead-letter topic in Kafka. It says for each: the table follows the rule and keeps Kafka out of the recovery path, and the topic is what most Kafka setups use. It also asks whether the offset moves in the transaction of the handler or the reader stays at least once.

## Decision

- A parked record is a row of the table `kafka_parked_record` in the database of the reader, with the group, the topic, the partition and the offset as its key, the value, the error, the number of tries and the time. The reason is the rule of the owner, as the issue gives it.
- The row is inserted and the offset is moved past the record in one transaction, which the offset in PostgreSQL makes possible.
- A handler answers done, never or later. Never parks at once. Later is tried again with the waits of before, and the reader tries to park the record at each 8th try. A reader sets another number with `Subscription::parking_after`.
- The reader stays at least once with a filter for repeats in each handler. The offset does not move in the transaction of the handler. The documents say that the effect happens once.
- Both readers go on past a parked record. The issue asks for the choice for each reader: a region total is a sum and a flow orders its steps by their type, so neither read model depends on the order of arrival.
- A staff member processes a row again or closes it with a reason, through `POST .../parked-records/{topic}/{partition}/{offset}/process-again` and `.../close`. The row keeps the name, the reason code, the reason and the evidence, and is never deleted.
- The gauge `jaypay_kafka_parked_records` counts the open rows and the alert `KafkaRecordParked` fires on the first one.

## What we gave up

- The dead-letter topic that most Kafka setups use, and the tools that read one.
- A record is parked only while PostgreSQL answers. While it is away the partition waits, as before.
- Each service that reads Kafka carries the table in a migration of its own.
- A record that waited for a database that failed for some statements only can be parked although it is whole, and a person has to process it again.
- The key of a parked record is not blocked: a later record of the same key is processed before the parked one.
