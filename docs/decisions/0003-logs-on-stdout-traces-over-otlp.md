# 0003. A Rust service writes its logs to stdout as JSON lines and sends its traces over OTLP

## Release

0.10.0 (unreleased)

## Status

accepted

## Context

The Java images send their logs to the Collector through a Logback appender inside the JVM, which a Rust service cannot reuse. The owner decided on 2026-11-30 in [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358) that the Rust services write their logs to stdout as one JSON object per line with the `trace_id` and `span_id` of the current span, send their traces over OTLP as today, and that one Collector per node collects both, reading the container log files with its `filelog` receiver. [#1](https://github.com/chrysaor/jaypay-rs/issues/1) asks the shared crate for that observability.

## Options

The owner's decision names one design. Its costs list two ways for Compose, which has no node agent: the Collector reads the Docker log files, or Compose keeps sending logs over OTLP.

## Decision

`backend/libs/common/src/observability.rs` sets up `tracing` for every Rust service.

- Every event is one JSON line on stdout with `timestamp`, `level`, `target`, `message`, the other `fields` of the event, and `trace_id` and `span_id` while a span is current. `RUST_LOG` sets the levels, `INFO` when it is unset.
- Spans go to the Collector over OTLP HTTP, to `OTEL_EXPORTER_OTLP_ENDPOINT`, with `service.name` set in the code and the resource of `OTEL_RESOURCE_ATTRIBUTES`. The W3C `traceparent` of an incoming request is the parent of its span, and every call to another service carries it on.
- No log is sent over OTLP, and the Collector is not changed in this PR.

## What we gave up

- Until the Collector reads the container log files, the logs of a Rust service are only in `docker compose logs` and `kubectl logs`. They are not in ClickHouse, the Grafana dashboards of logs and traces do not show them, and the step of `make smoke` that checks that every service shipped its logs to ClickHouse fails for money-aggregation-service.
- The Grafana log queries read the OTLP log columns, so they change when `filelog` brings these lines in.

## When to decide again

When the Collector gets its `filelog` receiver as a DaemonSet in the cluster and a way to read the Docker log files or OTLP logs in Compose, as chrysaor/JayPay#358 lists.

## Links

- Issue [#1](https://github.com/chrysaor/jaypay-rs/issues/1)
- Owner's decision [chrysaor/JayPay#358](https://github.com/chrysaor/JayPay/issues/358)
- The Collector reads these lines since [0004](0004-collector-reads-the-stdout-of-rust-services.md)
