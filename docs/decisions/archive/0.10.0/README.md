# Rust decisions for 0.10.0

[All decisions](../../README.md#archive) · [Release notes](../../../../CHANGELOG.md#0100---2026-12-02)

| # | Decision | Release | Status | Evidence |
| --- | --- | --- | --- | --- |
| [0001](0001-management-contract-and-metrics-of-the-java-images.md) | A Rust service serves the management port, the health paths and the HTTP metrics of the Java images | 0.10.0 | superseded by 0020 | [#1](https://github.com/chrysaor/jaypay-rs/issues/1) |
| [0002](0002-one-dockerfile-for-every-rust-service.md) | One Dockerfile builds every Rust service as a static binary on distroless, without BuildKit | 0.10.0 | accepted | [#1](https://github.com/chrysaor/jaypay-rs/issues/1) |
| [0003](0003-logs-on-stdout-traces-over-otlp.md) | A Rust service writes its logs to stdout as JSON lines and sends its traces over OTLP | 0.10.0 | accepted | [#1](https://github.com/chrysaor/jaypay-rs/issues/1), [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358) |
| [0004](0004-collector-reads-the-stdout-of-rust-services.md) | The Collector reads the stdout of the Rust services from the container log files | 0.10.0 | accepted | [#9](https://github.com/chrysaor/jaypay-rs/issues/9), [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358) |
| [0005](0005-postgres-through-sqlx-with-migrations-applied-at-start.md) | A Rust service reaches PostgreSQL through sqlx and applies its embedded migrations when it starts | 0.10.0 | accepted | [#10](https://github.com/chrysaor/jaypay-rs/issues/10) |
| [0006](0006-kafka-consumer-on-rskafka-with-offsets-in-postgres.md) | A Rust service reads Kafka through rskafka and keeps its offsets in its own PostgreSQL database | 0.10.0 | superseded by 0114 | [#15](https://github.com/chrysaor/jaypay-rs/issues/15) |
| [0007](0007-payment-service-leaves-a-flyway-baseline-at-version-4.md) | payment-service leaves a Flyway baseline at version 4 for the Java image | 0.10.0 | accepted | [#40](https://github.com/chrysaor/jaypay-rs/issues/40) |
| [0008](0008-durably-crates-start-in-jaypay-rs.md) | The durably crates for an outbox, an inbox, deadlines and sagas start in the backend workspace of jaypay-rs | 0.10.0 | accepted | [#2](https://github.com/chrysaor/jaypay-rs/issues/2) |
| [0009](0009-membership-service-seals-emails-with-aes-gcm.md) | membership-service seals emails with the aes-gcm crate | 0.10.0 | accepted | [#49](https://github.com/chrysaor/jaypay-rs/issues/49) |
| [0010](0010-saga-steps-call-other-services-over-http.md) | The steps of a saga call other services over HTTP instead of sending commands over Kafka | 0.10.0 | accepted | [#51](https://github.com/chrysaor/jaypay-rs/issues/51) |
| [0011](0011-money-service-leaves-a-flyway-baseline-at-version-3.md) | money-service leaves a Flyway baseline at version 3 for the Java image | 0.10.0 | accepted | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md) | money-service runs the top-up saga on the durably crates, in tables of a new migration that keep the sagas that ended | 0.10.0 | superseded by 0061 for the attempts of a deadline | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0013](0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md) | A credited top-up goes to the Kafka topic `jaypay.wallet.recharged` through the outbox, at least once | 0.10.0 | accepted | [#53](https://github.com/chrysaor/jaypay-rs/issues/53) |
| [0014](0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) | money-query-service counts the region totals in PostgreSQL from zero, once per message through `durably_inbox` | 0.10.0 | accepted | [#55](https://github.com/chrysaor/jaypay-rs/issues/55) |
| [0015](0015-the-stack-runs-every-service-from-the-rust-images.md) | The stack runs every service from the Rust images, without Axon Server or DynamoDB Local | 0.10.0 | accepted | [#59](https://github.com/chrysaor/jaypay-rs/issues/59) |
| [0016](0016-the-local-cluster-runs-on-kind.md) | The local cluster runs on kind instead of minikube | 0.10.0 | accepted | [#57](https://github.com/chrysaor/jaypay-rs/issues/57) |
| [0017](0017-durably-crates-under-mit-or-apache-2.md) | The durably crates are licensed under MIT or Apache-2.0, with both texts in each crate | 0.10.0 | accepted | [#74](https://github.com/chrysaor/jaypay-rs/issues/74) |
| [0018](0018-rust-images-are-published-as-jaypay-rs.md) | The Rust images are published as jaypay-rs-<name>, and the Java images keep jaypay-<name> | 0.10.0 | accepted | [#79](https://github.com/chrysaor/jaypay-rs/issues/79) |
