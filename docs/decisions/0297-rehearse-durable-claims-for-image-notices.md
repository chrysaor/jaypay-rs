# 0297. Rehearse durable claims for image notices

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The memory-only image notice rehearsal loses claims when its process exits. Independent publishers need shared state to prevent repeated issue creation and alerts when a reply or a database commit response is lost.

## Options

- Retain process-local claims, which keep the offline replay simple but cannot coordinate separate processes.
- Use a shared PostgreSQL store for the isolated rehearsal. Transactions arbitrate durable claims while the simulated provider keeps its record of deliveries outside the database.
- Add a queue, which would need its own recovery and reconciliation across the queue, database and provider.

## Decision

Pilot shared claims in disposable PostgreSQL 18 with independently connected workers and simulated provider effects. Reserve the claim and commit an exclusive dispatch before calling the provider. Require a receipt tied to the dispatched attempt to confirm delivery. Keep the simulated provider disabled across database rollback. See the [recovery rehearsal](../runbooks/runtime-image-inventory.md#rehearse-durable-notice-recovery).

## What we gave up

PostgreSQL cannot make a provider write atomic with a database commit. An uncertain attempt can stay pending until the operator has authoritative evidence. The pilot assumes trusted input, one open episode per repository and category, and synthetic evidence for provider receipts and reconciliation. It leaves the live publisher unchanged.

## When to decide again

Before integration, verify intake and batch identity, closure and reopening, provider receipt and absence evidence, and how an independent authority stops old writers and keeps sends disabled through restore. Require evidence of zero duplicate effects and zero false confirmations across the isolated failure cases. Decide on live use separately.

## Links

- [Running images and reviewed pilot design (#1021)](https://github.com/chrysaor/jaypay-rs/issues/1021)
- [PostgreSQL 18 INSERT](https://www.postgresql.org/docs/18/sql-insert.html)
