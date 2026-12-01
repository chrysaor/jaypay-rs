# Changelog

What each release adds and changes, newest first. Every PR into `develop` that changes behaviour adds a line to Unreleased, and `make release-branch` turns Unreleased into the new version. The format is checked by `make verify`, and the rules are in [CONTRIBUTING.md](CONTRIBUTING.md#changelog). The releases of the Java version up to 0.9.0 are in [its changelog](https://github.com/chrysaor/JayPay/blob/v0.9.0/CHANGELOG.md).

## [Unreleased]

### Added

- membership-service has a Rust version in `backend/services/membership-service` that answers every endpoint of the Java 0.9.0 image, takes over the `membership` database the Java image filled, reads the emails it encrypted with the Vault key, and leaves a database the Java image still starts on. The stack keeps running the Java image until the other services of the top-up saga exist in Rust ([#49](https://github.com/chrysaor/jaypay-rs/issues/49))
- banking-service has a Rust version in `backend/services/banking-service` that answers every endpoint of the Java 0.9.0 image, takes over the `banking` database the Java image filled, and leaves a database the Java image still starts on. It adds two internal endpoints, `POST /banking/firmbanking/recharge` and `POST /banking/firmbanking/recharge/rollback`, through which the top-up saga charges and refunds over HTTP instead of Axon. The stack keeps running the Java image until the other services of the top-up saga exist in Rust ([#51](https://github.com/chrysaor/jaypay-rs/issues/51))

### Changed

- money-aggregation-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It answers as before, needs no PostgreSQL, Kafka or Axon Server, and writes its logs to stdout as JSON lines ([#1](https://github.com/chrysaor/jaypay-rs/issues/1))
- The OpenTelemetry Collector reads the stdout of the Rust services from the container log files and stores their logs in ClickHouse next to those of the Java images, with the service, level, trace and span ids, so the log dashboards and the logs of a trace show them. In Compose it runs as root with no capability to read the Docker log files, and in the cluster it runs as a DaemonSet, one pod on each node ([#9](https://github.com/chrysaor/jaypay-rs/issues/9))
- remittance-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It answers as before, keeps the remittances the Java version stored, and the Java image still runs on the database it leaves. It takes `DATABASE_URL` and `DATABASE_PASSWORD` instead of the `SPRING_DATASOURCE_*` variables, no longer needs Axon Server, and no longer reads `REMITTANCE_AMOUNT_MAX` ([#10](https://github.com/chrysaor/jaypay-rs/issues/10))
- event-flow-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It answers the flows as before, keeps the flows the Java version stored, and the Java image still runs on the database it leaves. It takes `DATABASE_URL` and `DATABASE_PASSWORD` instead of the `SPRING_DATASOURCE_*` variables, no longer needs Axon Server, no longer reads `FLOW_RETENTION_PERIOD`, and keeps its Kafka offsets in its database, so its first start reads the retained flow topic again without storing a step twice ([#15](https://github.com/chrysaor/jaypay-rs/issues/15))
- payment-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It takes payments, keeps merchants, settles and pays out, and holds the payout stop as before, keeps the payments, payouts and stops the Java version stored, and the Java image still runs on the database it leaves. It takes `DATABASE_URL` and `DATABASE_PASSWORD` instead of the `SPRING_DATASOURCE_*` variables, no longer needs Axon Server, and no longer reads `PAYMENT_AMOUNT_MAX` or `PAYMENT_FEE_RATE_BASIS_POINTS` ([#40](https://github.com/chrysaor/jaypay-rs/issues/40))

### Fixed

- `make up` in a checkout without `infra/docker/.env`, such as a new git worktree, stops and names the cause when the volumes of the Compose project `jaypay` already exist, instead of writing new passwords that the databases in those volumes reject. Copy `infra/docker/.env` from the checkout that created the volumes ([#14](https://github.com/chrysaor/jaypay-rs/issues/14))
