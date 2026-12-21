# 0026. Readiness follows PostgreSQL and liveness does not

## Release

0.12.0

## Status

accepted

## Context

Since decision [0001](../0.10.0/0001-management-contract-and-metrics-of-the-java-images.md), `/health/live` and `/health/ready` on the management port answered `UP` while the process answered, and only `/health` checked PostgreSQL. A pod that lost PostgreSQL stayed in its Service and answered 500. [#73](https://github.com/chrysaor/jaypay-rs/issues/73) asks what each probe says about the dependencies.

## Options

- Both probes stay process-only.
- Readiness checks PostgreSQL and liveness stays process-only.
- Both probes check PostgreSQL.

## Decision

The owner picked the second option.

- `/health/ready` answers what `/health` answers: 200 `UP` when `SELECT 1` returns within 2 seconds, 503 `DOWN` otherwise. A service without a database answers `UP`.
- `/health/live` stays 200 `UP` while the process answers, so Kubernetes does not restart a service for a failure of its database, which a restart does not cure.
- The readiness probe of the chart is unchanged: every 5 seconds, 3 failures. A pod leaves its Service about 15 seconds after PostgreSQL stops answering it and returns with the first check that passes.
- Kafka, Keycloak, Vault and the other services are not part of readiness.

## What we gave up

- When PostgreSQL is away for every pod of a service, the Service has no endpoint, and the gateway answers 503 where the service answered 500.
- Every readiness check takes a connection of the pool of 3 for one query.

## When to decide again

When a service gets a dependency without which it can answer nothing, or when the readiness query shows up in the pool gauges.

## Links

- Issue [#73](https://github.com/chrysaor/jaypay-rs/issues/73)
- Decision [0020](../0.11.0/0020-the-management-port-answers-health-and-metrics.md)
