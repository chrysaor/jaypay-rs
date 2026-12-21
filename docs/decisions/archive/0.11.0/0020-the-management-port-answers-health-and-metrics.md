# 0020. The management port answers /health and /metrics, and the pool gauges are db_pool_connections

## Release

0.11.0

## Status

accepted

## Context

Decision [0001](../0.10.0/0001-management-contract-and-metrics-of-the-java-images.md) gave a Rust service the paths and the metric names of the Java images, because the charts, Compose, Prometheus and the dashboards were fixed outside the one service that moved first. Since decision [0015](../0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) every service is the Rust one, and the names of Spring Boot Actuator and of Hikari described nothing the stack runs, see [#90](https://github.com/chrysaor/jaypay-rs/issues/90).

## Options

- Keep the names of decision 0001.
- Rename the paths and the pool gauges, and keep the names that are not Spring's.

## Decision

The owner chose the rename on 2026-12-03. The owner's reason: the Spring names have to change. The reasons the issue gives for each name: the pool values come from the sqlx pool, not from Hikari, and `http_server_requests_seconds` and `http_client_requests_seconds` are a common convention, not a Spring one.

- The management port stays 9080 and the service port 8080.
- The management port answers `/health`, `/health/live`, `/health/ready` and `/metrics`. The `/actuator` paths answer 404.
- The pool gauges are `db_pool_connections_active`, `db_pool_connections_idle`, `db_pool_connections_pending` and `db_pool_connections_max`.
- `http_server_requests_seconds` and `http_client_requests_seconds` keep their names and their labels `method`, `uri`, `status` and `outcome`.
- The error bodies stay as decision 0001 set them, because the endpoint contract holds them.
- The probes of the chart, the health checks of Compose, the scrape of Prometheus, the alerts, the dashboard, the smoke scripts and the docs change in the same PR. The Collector loses its filter for `/actuator` spans, which matched nothing, because the management port writes no span.

## What we gave up

- A scrape of `/actuator/prometheus`, a probe of an `/actuator/health` path and an alert or a panel on `hikaricp_connections_*` outside this repository stop working with 0.11.0 and have to change with it. The service answers no old name next to the new one.
- A Java 0.9.0 image cannot be deployed by the chart of 0.11.0, whose probes ask for `/health/live` and `/health/ready`.

## When to decide again

When something outside this repository that cannot change needs one of the old names.

## Links

- Issue [#90](https://github.com/chrysaor/jaypay-rs/issues/90)
- Decision [0001](../0.10.0/0001-management-contract-and-metrics-of-the-java-images.md), which this replaces
