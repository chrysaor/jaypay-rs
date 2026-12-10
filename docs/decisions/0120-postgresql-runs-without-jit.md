# 0120. PostgreSQL runs without JIT

## Release

0.17.0 (unreleased)

## Status

accepted

## Context

The load test of [#155](https://github.com/chrysaor/jaypay-rs/issues/155) killed PostgreSQL three times at 20 to 80 payments a second. The container reached its limit of 512 MiB, the kernel killed a backend, and PostgreSQL closed every connection and recovered. `jit` was on, the default. A backend that compiled one query kept `libLLVM` and about 20 MiB of its own, and the pools of the services kept such backends. Under the same load the anonymous memory was at most 311 MiB with `jit = on` and 166 MiB with `jit = off`, 11 backends held `libLLVM` against none, and the 99th percentile of a payment at 80 a second was 1.75 s against 0.02 s. One query above `jit_above_cost` was found, the schedule of bank statements of banking-service at an estimated cost of 207,051. The ones of payment-service were not found, because `pg_stat_activity` cuts a query at 1024 bytes. [#448](https://github.com/chrysaor/jaypay-rs/issues/448) named two ways: run without JIT, or find and change the queries.

## Options

- **Turn JIT off.** One setting in each place PostgreSQL is started. A query that would gain from compiling runs without it.
- **Find and change every query above `jit_above_cost`.** Keeps JIT for a query that gains. The queries of payment-service are not known, and a new query can cross the line again without a check that notices.
- **Raise the memory limit.** Hides the growth and does not bound it, because every pooled backend can hold the memory.

## Decision

PostgreSQL starts with `jit=off` in `infra/docker/compose.yaml` and in the chart, and the Aurora module sets `jit` to 0 in a cluster parameter group of the major version. `make verify` fails when Compose or a rendered environment starts PostgreSQL without the setting. The queries of the services are short reads and writes of a few rows, and the run that measured both settings was faster without JIT.

## What we gave up

- Compiled execution for a long analytic query, of which the services have none today.
- Knowing which queries of payment-service crossed `jit_above_cost`.

## When to decide again

When a service runs long analytic queries on this database, such as a report over many rows.

Looked at again on 2026-12-10 with the list of [#455](https://github.com/chrysaor/jaypay-rs/issues/455), and kept. Three statements of the services are estimated above 100,000: the reconciliation of each merchant in payment-service, 586,897, which reads every payment in 24 ms and is to change, [#465](https://github.com/chrysaor/jaypay-rs/issues/465), the review counts of remittance-service, 394,636, whose subqueries the planner charges to every row, and the schedule of bank statements, 207,051, a wrong row estimate of a table with one row. None is a query that compiling makes faster.

## Links

- [#448](https://github.com/chrysaor/jaypay-rs/issues/448)
- [#455](https://github.com/chrysaor/jaypay-rs/issues/455), [#465](https://github.com/chrysaor/jaypay-rs/issues/465)
- [#155](https://github.com/chrysaor/jaypay-rs/issues/155)
