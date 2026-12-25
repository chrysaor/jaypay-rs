# 0006. A Rust service reads Kafka through rskafka and keeps its offsets in its own PostgreSQL database

## Release

0.10.0

## Status

superseded by [0114](../0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md)

## Context

event-flow-service is the first Rust service that reads from Kafka. [#15](https://github.com/chrysaor/jaypay-rs/issues/15) asks for it to read `jaypay.flow.events`, which the Rust remittance-service and the Java images write, to take over the `event_flow` database the Java 0.9.0 image filled, and to leave a database the Java image still starts on, and it names the consumer as the one every later service uses, so it lives in `backend/libs/common`. The Java image reads the topic in the consumer group `event-flow-service` from the earliest record, keeps its offsets in Kafka, and stores each step once per flow and step, so a record handed twice keeps its first copy.

The producer of `backend/libs/common/src/flow.rs` already talks to Kafka through `rskafka` 0.6.0, a pure Rust client. Its README says it has no consumer groups and no offset tracking and fits workloads that track offsets apart from Kafka. The other Rust client, `rdkafka`, wraps librdkafka, which its build compiles from C with a GNU toolchain and make. The images are static musl binaries on distroless built by one Dockerfile ([decision 0002](0002-one-dockerfile-for-every-rust-service.md)), and the rdkafka README does not cover a musl build. A service in Rust that uses PostgreSQL applies its migrations itself ([decision 0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md)).

## Options

- `rdkafka`, with consumer groups and offsets committed to Kafka like the Java image.
- `rskafka`, already in the workspace, with the offsets kept by the service.

## Decision

- `backend/libs/common/src/consumer.rs` reads with `rskafka`. `Consumer::start` takes a group name, a topic, the bootstrap servers, the service's `Database` and a `Handler`, and `flow::consume_steps` starts one on `jaypay.flow.events`.
- The offsets live in the table `kafka_consumer_offset`, keyed by group, topic and partition, which each consuming service creates with a migration. A partition without a stored offset, or with an offset Kafka no longer holds, starts at its earliest record, like `auto-offset-reset: earliest` of the Java image.
- One task reads each partition and finds new partitions every 5 seconds. A partition whose task ended, because its handler panicked, starts again at its stored offset at the next look. It hands each record to the handler in order and stores the next offset after the batch, so delivery is at least once and the handler makes a record handed again harmless. event-flow-service does that with `ON CONFLICT DO NOTHING` on the step and a recomputed summary under an advisory lock on the flow.
- A handler that answers `Retry` gets the same record again, after half a second and then twice as long each time up to 30 seconds, and the partition waits behind it. event-flow-service answers `Retry` while PostgreSQL does not answer, and skips a record it cannot read.
- Each record runs in a consumer span whose parent is the `traceparent` header, so a trace goes from the producer's request to the step.

## What we gave up

- There is no consumer group: every instance reads every partition. With one replica that costs nothing, and more replicas would do the same work more than once.
- The first start on the Java database reads the whole retained topic again, because the Java offsets are in Kafka. Running the Java image again reads from the offsets of its own group. Both are harmless because a step is stored once.
- While the Java image and the Rust service run side by side during a rollout, both write the summary of a flow. The Rust service recomputes it from all steps each time.
- A record PostgreSQL keeps refusing for being unavailable is tried until it is stored, where the Java image skipped a record after ten attempts. A record PostgreSQL refuses as invalid is logged and skipped.
- The Kafka consumer metrics that the dashboard Service overview reads from the Java images have no counterpart yet.

## When to decide again

When a service needs more than one replica to share the partitions of a topic, or a dashboard needs consumer lag.

## Links

- Issue [#15](https://github.com/chrysaor/jaypay-rs/issues/15)
- [rskafka](https://github.com/influxdata/rskafka), [rust-rdkafka](https://github.com/fede1024/rust-rdkafka)
