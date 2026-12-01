# Changelog

What each release adds and changes, newest first. Every PR into `develop` that changes behaviour adds a line to Unreleased, and `make release-branch` turns Unreleased into the new version. The format is checked by `make verify`, and the rules are in [CONTRIBUTING.md](CONTRIBUTING.md#changelog). The releases of the Java version up to 0.9.0 are in [its changelog](https://github.com/chrysaor/JayPay/blob/v0.9.0/CHANGELOG.md).

## [Unreleased]

### Changed

- money-aggregation-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It answers as before, needs no PostgreSQL, Kafka or Axon Server, and writes its logs to stdout as JSON lines, which do not reach ClickHouse yet ([#1](https://github.com/chrysaor/jaypay-rs/issues/1))
- remittance-service runs the Rust image that `make images` builds instead of the Java 0.9.0 image. It answers as before, keeps the remittances the Java version stored, and the Java image still runs on the database it leaves. It takes `DATABASE_URL` and `DATABASE_PASSWORD` instead of the `SPRING_DATASOURCE_*` variables, no longer needs Axon Server, and no longer reads `REMITTANCE_AMOUNT_MAX` ([#10](https://github.com/chrysaor/jaypay-rs/issues/10))
