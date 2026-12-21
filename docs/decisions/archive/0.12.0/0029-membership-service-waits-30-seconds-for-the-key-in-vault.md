# 0029. membership-service waits 30 seconds for the key in Vault

## Release

0.12.0

## Status

superseded by [0039](../0.14.0/0039-a-service-waits-120-seconds-for-its-database-and-for-vault.md), which raises the 30 seconds to 120 and keeps the rest

## Context

membership-service reads the key that encrypts the email from Vault once, at the start, and exited with code 1 when the read failed. While the whole cluster starts at once, the service started before Vault held the key, and Kubernetes started it again twice on staging. Decision [0025](0025-a-service-waits-30-seconds-for-its-database-at-the-start.md) ended the same restarts for the database. [#126](https://github.com/chrysaor/jaypay-rs/issues/126) asks whether the read of the key waits too.

## Options

- Leave it: the service exits and Kubernetes starts it again.
- The service retries the read for a short time before it exits, as it does for its database.

## Decision

The owner picked the retry.

- The service reads the key once a second for up to 30 seconds while the read fails: Vault does not answer, answers with a status other than success, or holds no field `key`. Each failed attempt is a WARN line.
- After 30 seconds the service exits with code 1 and the failure in its log, as before, and the orchestrator starts it again.
- Only the read at the start waits. The service does not read the key again.

## What we gave up

- A token that Vault refuses is waited for too, because the service does not tell it from a Vault that is still starting. The start then fails 30 seconds later than before.
- With a database and a Vault that are both away, the start takes up to 60 seconds to fail. The startup probe of the chart allows 300.

## When to decide again

When a cold start of the cluster still restarts membership-service, or when another service reads from Vault at its start.

## Links

- Issue [#126](https://github.com/chrysaor/jaypay-rs/issues/126)
- Decision [0025](0025-a-service-waits-30-seconds-for-its-database-at-the-start.md)
