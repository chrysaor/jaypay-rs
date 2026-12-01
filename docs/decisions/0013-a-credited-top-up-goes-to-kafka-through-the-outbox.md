# 0013. A credited top-up goes to the Kafka topic jaypay.wallet.recharged through the outbox

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

In the Java version 0.9.0, the top-up saga publishes `WalletRechargedEvent` through Axon after it added the amount, with the `rechargingRequestId`, the member and the amount, and money-query-service counts it. Without Axon, [#53](https://github.com/chrysaor/jaypay-rs/issues/53) has to carry the same fact to the Rust money-query-service of the next PR, which is to read it into its `durably_inbox` and count the totals of each region.

## Options

Only one was recorded: money-service writes the message to `durably_outbox` in the transaction that credits the wallet, and a relay sends it to the Kafka topic `jaypay.wallet.recharged`.

## Decision

When the bank confirmed the charge of a top-up, the saga adds the amount and writes a `wallet-recharged` message to `durably_outbox` in the same transaction, under the outbox key `wallet-recharged:<membershipId>`, so the messages of one member leave in the order they were credited. One dispatcher in each instance sends it with the producer of `jaypay_common`, on rskafka like the other Rust services, to `jaypay.wallet.recharged` with the member id as the record key, and waits for Kafka to acknowledge it before it deletes the row. The value is JSON:

```json
{"rechargingRequestId":"<request id>","membershipId":"<member id>","amount":700,"rechargedAt":"2026-12-01T12:00:00.000Z","messageId":"<uuid>"}
```

`messageId` is the id of the outbox message. A message that Kafka acknowledged while its dispatcher lost its lease, or stopped before it deleted the row, is sent again with the same `messageId`, so the topic is at least once and a reader drops a repeat by `messageId`. A message waits in the outbox, retried after 1 second and doubling up to 60 seconds, while Kafka does not answer.

## What we gave up

- A reader sees a credit twice when a send is repeated, and has to keep the `messageId`s it handled.
- No service reads the topic until money-query-service does, so the messages stay in Kafka for its retention only.
- The stack has to create the topic or let the broker create it, which the PR that moves money-service to Rust sets up.

## When to decide again

When money-query-service needs more than the member, the amount and the time of a credit, or when another service has to learn of a credit before it is committed.

## Links

- Issue [#53](https://github.com/chrysaor/jaypay-rs/issues/53)
- Decision [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md)
- `WalletRechargedEvent` of [the Java version 0.9.0](https://github.com/chrysaor/JayPay/blob/v0.9.0/backend/libs/common/src/main/java/com/jaypay/common/event/WalletRechargedEvent.java)
