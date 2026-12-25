# 0025. A service waits 30 seconds for its database at the start

## Release

0.12.0

## Status

superseded by [0039](../0.14.0/0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md), which raises the 30 seconds to 120 and keeps the rest

## Context

While the whole cluster starts at once, a Rust service exited with code 1 when the name of its database did not resolve yet, and Kubernetes started it again two or three times. Nothing was lost. The restarts showed up as noise in the pod list and in the restart count. [#106](https://github.com/chrysaor/jaypay-rs/issues/106) asks whether to leave it.

## Options

- Leave it: the service exits and the orchestrator starts it again.
- The service retries the first connection for a short time before it exits.

## Decision

The owner picked the short retry.

- `Database::connect` in `backend/libs/common` tries the first connection once a second for up to 30 seconds while the attempt ends in an I/O failure: the name does not resolve, the port refuses, or the connection breaks. Each failed attempt is a WARN line.
- An attempt gets 2 seconds. One without an answer is given up and counts as a failed attempt, see [#137](https://github.com/chrysaor/jaypay-rs/issues/137).
- After 30 seconds the service exits with code 1 and the failure in its log, as before, and the orchestrator starts it again. A database that stays away still shows up in the restart count.
- A failure that waiting does not cure ends the start at once: a refused password, a database that does not exist, a URL that does not parse.
- Only the first connection waits. A connection lost later is handled by the pool and by readiness, see decision [0026](0026-readiness-follows-postgresql-and-liveness-does-not.md).

## What we gave up

- A service whose database is away for good takes 30 seconds longer to exit each time.
- PostgreSQL that accepts connections and answers "the database system is starting up" is not waited for, because that answer is not an I/O failure. The service exits and starts again, as before.

## When to decide again

When a cold start of the cluster still restarts services, or when the 30 seconds hide a failure that should be seen sooner.

## Links

- Issue [#106](https://github.com/chrysaor/jaypay-rs/issues/106)
- Issue [#44](https://github.com/chrysaor/jaypay-rs/issues/44), which saw the restarts
