# 0014. money-query-service counts the region totals in PostgreSQL, from zero

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

In the Java version 0.9.0, money-query-service handles `WalletRechargedEvent` through Axon, reads the address of the member from membership-service, and adds the amount to a total per address and a total per address and day in a DynamoDB table, with an item per top-up under `recharge#<rechargingRequestId>` so that a top-up is added once. Its PostgreSQL database `money_query` holds only the Axon tables. [#55](https://github.com/chrysaor/jaypay-rs/issues/55) asks for a Rust version that keeps the totals in PostgreSQL, so that the stack no longer needs Axon Server or DynamoDB Local, and that reads the topic `jaypay.wallet.recharged` that money-service writes ([decision 0013](0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md)) and adds each top-up once with `durably_inbox`.

## Options

Only one was recorded for each question:

- The totals go to the tables `region_total` and `region_daily_total` in the service's own database, as #55 names them.
- The totals the Java image kept in DynamoDB are not moved. The owner decided on 2026-12-01 that the totals start from zero.
- The offsets are kept the way the consumer of `jaypay_common` keeps them, in the table `kafka_consumer_offset` of the service's database ([decision 0006](0006-kafka-consumer-on-rskafka-with-offsets-in-postgres.md)). The Rust services have no consumer that commits offsets to a Kafka consumer group.

## Decision

- The service takes over the database `money_query`. Its first migration is the Java 0.9.0 schema, the Axon tables, with `if not exists`. Like event-flow-service it leaves `flyway_schema_history` as it is, because the Java image has one migration and takes such a database over at version 1. The second migration creates `durably_inbox` from the `MIGRATIONS` of `durably-inbox`, and a test checks that it is the same SQL. The third creates `region_total` (`address` text, `balance` bigint, `updated_at`), keyed by `address`, `region_daily_total` (`address`, `day` date, `balance` bigint, `updated_at`), keyed by `address` and `day`, and `kafka_consumer_offset`. `balance` is the name of the amount in the DynamoDB items of the Java image.
- The service reads `jaypay.wallet.recharged` in the group `money-query-service`. For each message it reads the address from `GET /memberships/{membershipId}` as the Java image does: it asks again every 2 seconds for 15 seconds while membership-service fails, then leaves the top-up out with an `ERROR`, and leaves out a member that does not exist or has no address with a `WARN`.
- In one transaction it records the `messageId` of the message in `durably_inbox` under the consumer `money-query-service` and adds the amount to the total of the address and to the total of the address on the UTC day of `rechargedAt`. A message that a committed transaction already recorded changes nothing, and a second instance that handles the same message at the same time waits for the first and then changes nothing.
- A record that is not JSON of a whole top-up is skipped with a `WARN`. While PostgreSQL does not answer, the consumer hands the record again.
- `GET /money/query/get-money-sum-by-address/{address}` answers the total of the address from `region_total`, 0 when there is none, and 500 with the default error body when PostgreSQL fails.

## What we gave up

- The totals that the Java image counted in DynamoDB stay there, and the Rust service starts at 0 for every address.
- `durably_inbox` grows by one row per top-up. Nothing deletes them.
- A message handed again asks membership-service again before the inbox drops it.
- The day total takes the day the wallet was credited, where the Java image took the day it handled the event. No endpoint reads the day total.
- A top-up is kept once per `messageId`, where the Java image kept it once per `rechargingRequestId`. money-service writes one message per credited top-up, so both count a top-up once.
- Every instance reads every partition, as in decision 0006.

## When to decide again

When the rows of `durably_inbox` need to be removed, when more than one replica has to share the partitions of the topic, or when the totals of the Java image are wanted after all.

## Links

- Issue [#55](https://github.com/chrysaor/jaypay-rs/issues/55)
- Decision [0006](0006-kafka-consumer-on-rskafka-with-offsets-in-postgres.md), [0008](0008-durably-crates-start-in-jaypay-rs.md), [0013](0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md)
- `DynamoDBAdapter` of [the Java version 0.9.0](https://github.com/chrysaor/JayPay/blob/v0.9.0/backend/services/money-query-service/src/main/java/com/jaypay/money/query/adapter/out/aws/dynamodb/DynamoDBAdapter.java)
