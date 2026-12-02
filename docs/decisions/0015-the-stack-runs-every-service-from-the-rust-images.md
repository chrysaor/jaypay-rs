# 0015. The stack runs every service from the Rust images, without Axon Server or DynamoDB Local

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

Until this change the stack ran membership-service, banking-service, money-service and money-query-service from the Java 0.9.0 images, next to Axon Server and DynamoDB Local, while their Rust versions waited in `backend/services`. [#59](https://github.com/chrysaor/jaypay-rs/issues/59) notes that the top-up saga ties the four services together through Axon Server, so they cannot move one at a time: the Java saga sends its commands and events through Axon Server, and the Rust saga calls the other services over HTTP ([decision 0010](0010-saga-steps-call-other-services-over-http.md)). The owner decided on 2026-12-01 to remove DynamoDB from the Rust version.

## Options

Only one was recorded: switch the four services together and remove Axon Server and DynamoDB Local in the same change.

## Decision

- `infra/docker/service-images.yaml` names `jaypay/<service>` with `pull_policy: never` for the four services, so `make images` builds every service and no service image is pulled.
- The four services take the variables of the Rust versions, `DATABASE_URL`, `DATABASE_PASSWORD`, `KAFKA_BOOTSTRAP_SERVERS`, `SERVICE_*_URL`, `VAULT_ADDR`, `VAULT_TOKEN` and `CUSTOMER_ACCOUNTS_*`, in Compose and in every environment under `deploy/envs`, with the memory limit of 64 MiB that the other Rust services have.
- Axon Server and DynamoDB Local leave Compose, the dependency chart, the environments, the network policy and the smoke test. The Terraform module of the DynamoDB table and `compose.aws.yaml` go too, and `infra/terraform/envs/dev` keeps only the provider.
- The Rust version starts empty and does not migrate the events that Axon Server holds, as the owner decided. The region totals start at zero, as in [decision 0014](0014-money-query-service-counts-region-totals-in-postgres-from-zero.md).
- The Axon and Flyway tables of the Java version stay in each database, and the chart keeps its name `spring-service`.

## What we gave up

- A top-up that the Java saga started and had not finished stays running in `wallet_change`, because no service reads its saga from Axon Server any more.
- The events and aggregates in Axon Server, and the totals in DynamoDB, are left behind in their volumes and table.
- The saga of the Rust version differs from the Java saga: a deadline that passes before the charge was sent ends the top-up as failed without a rollback, a 4xx answer fails a step at once, and no sweep runs.

## When to decide again

When a top-up that the Java saga left running has to be settled, or when the region totals of the Java version are wanted after all.

## Links

- Issue [#59](https://github.com/chrysaor/jaypay-rs/issues/59)
- Decisions [0010](0010-saga-steps-call-other-services-over-http.md), [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md), [0013](0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md), [0014](0014-money-query-service-counts-region-totals-in-postgres-from-zero.md)
