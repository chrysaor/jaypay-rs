# 0001. A Rust service serves the management port, the health paths and the HTTP metrics of the Java images

## Release

0.10.0

## Status

superseded by [0020](../0.11.0/0020-the-management-port-answers-health-and-metrics.md)

## Context

[#1](https://github.com/chrysaor/jaypay-rs/issues/1) moves money-aggregation-service, the first service, from its Java 0.9.0 image to Rust, and asks for "health and Prometheus metrics on the paths and the port that the stack, the charts and the dashboards already use". Those are fixed outside the service: the `spring-service` chart probes `/actuator/health/liveness` and `/actuator/health/readiness` on the port `management`, 9080, Compose checks `/actuator/health` on 9080, Prometheus scrapes `/actuator/prometheus` on 9080 of every service, `make smoke` checks that every service is a target that is up and that the service port answers no Actuator path, and the dashboard Service overview reads `http_server_requests_seconds` and `http_client_requests_seconds` by `uri` and `status`.

## Options

The issue sets the target, and the owner's brief for the work asked for the same names and labels the dashboards and alerts use. Only that option was recorded.

## Decision

The crate `backend/libs/common` gives every Rust service the same management contract.

- The service port is 8080 and the management port 9080, both in `server.rs`.
- The management port answers `/actuator/health`, `/actuator/health/liveness` and `/actuator/health/readiness` with 200 and `{"status":"UP"}`, and `/actuator/prometheus` with the metrics in the OpenMetrics text format. Every other path answers the 404 body of Spring, `timestamp`, `status`, `error` and `path`, and so does every path the service port does not route, Actuator and the OpenAPI pages among them.
- `http_server_requests_seconds` and `http_client_requests_seconds` are histograms with the labels `method`, `uri`, `status` and `outcome` that Micrometer writes. `uri` is the route template, `NOT_FOUND` or `UNKNOWN` when no route matched, and the template of the call for the client. A client call that got no answer has `status="IO_ERROR"` and `outcome="UNKNOWN"`. Requests to the management port are not counted.
- The error bodies of the Java services stay: the 400, 404, 405, 415 and 500 bodies of Spring and the `error` and `message` body of a refusal.

## What we gave up

- The JVM, Hikari and Kafka panels of the dashboard Service overview show nothing for a Rust service, because it has no such metrics.
- Micrometer's `error` and `exception` labels and the `_max` gauge are not written. No dashboard or alert reads them.
- Health is always `UP` while the process answers. It checks no dependency. `/actuator/health` of the Java image also checked its database, which the Rust service does not use.

## When to decide again

When the dashboards get panels for Rust services, or when a Rust service has a dependency that readiness should wait for.

## Links

- Issue [#1](https://github.com/chrysaor/jaypay-rs/issues/1)
