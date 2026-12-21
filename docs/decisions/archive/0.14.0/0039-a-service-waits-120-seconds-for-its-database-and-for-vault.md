# 0039. A service waits 120 seconds for its database and for Vault at the start

## Release

0.14.0

## Status

accepted

## Context

Decision [0025](../0.12.0/0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) gave a service 30 seconds for its first connection to PostgreSQL, and decision [0029](../0.12.0/0029-membership-service-waits-30-seconds-for-the-key-in-vault.md) gave membership-service the same time for the key in Vault. Both read one constant, `START_WAIT` in `backend/libs/common/src/database.rs`. 0025 names the event that reopens it: a cold start of the cluster that still restarts services.

On 2026-12-05 `make k8s-up` on a new cluster reported one restart each of banking-service, event-flow-service, membership-service and money-query-service of production. Each ran for 30 seconds, logged `no answer to the connection within 2 seconds` on every attempt and exited. The second start connected at once. [#183](https://github.com/chrysaor/jaypay-rs/issues/183) adds that the database on AWS is Aurora Serverless v2, which pauses without a connection and takes time to resume.

## Options

- Leave it: the service exits and Kubernetes starts it again.
- A longer wait in the service.
- An init container in front of each service that waits for the database.
- Argo CD sync waves that deploy the dependencies before the services.

## Decision

The owner picked the longer wait.

- `START_WAIT` is 120 seconds instead of 30. It is the time a service waits for the first connection to PostgreSQL and the time membership-service waits for the key in Vault.
- Everything else of 0025 and 0029 stays: one attempt a second, 2 seconds for an attempt to PostgreSQL, a WARN line for each failed attempt, exit code 1 after the wait, and no wait for a failure that waiting does not cure.
- The startup probe of the service chart allows 300 seconds, so a service that waits the whole time is not killed before it exits by itself.

## What we gave up

- A service whose database is away for good takes 120 seconds to exit each time, and membership-service with a token that Vault refuses fails 120 seconds after its start.
- The wait is a constant. An environment cannot set its own.
- The time Aurora Serverless v2 takes to resume was not measured. 120 seconds is not proven to cover it.

## When to decide again

When a cold start of the cluster or a start against a paused Aurora still restarts services, or when the 120 seconds hide a failure that should be seen sooner.

## Links

- Issue [#183](https://github.com/chrysaor/jaypay-rs/issues/183)
- Decisions [0025](../0.12.0/0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) and [0029](../0.12.0/0029-membership-service-waits-30-seconds-for-the-key-in-vault.md), whose duration this replaces
