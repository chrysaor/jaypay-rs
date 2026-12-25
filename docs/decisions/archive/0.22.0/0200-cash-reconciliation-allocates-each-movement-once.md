# 0200. Cash reconciliation allocates each movement once

## Release

0.22.0

## Status

proposed

## Context

A later revision of a statement can carry the same bank transaction. Two instances can also try to allocate the same posting at once. [#687](https://github.com/chrysaor/jaypay-rs/issues/687)

## Options

1. Keep one allocation per statement revision and check for earlier use in the application.
2. Keep immutable allocations with database constraints on the identities consumed by each allocation.

## Decision

Use option 2. Money-service keeps one allocation per account, currency and request, and uses a distinct request for a return. Each bank transaction number can be allocated once within its account and currency. Each expected movement and physical ledger line can be allocated once. The statement day and revision are evidence. Conflicting revised evidence requires review.

A complete statement and a trusted link between the bank account and the expected posting precede matching. Match the exact request, account, currency, signed amount and actual BANK line. A documented batch must name all its members and match the signed sum. Only 1:1, 1:N and N:1 matches qualify. Ambiguity leaves the movement for review.

Write the group in one transaction. A retry succeeds as a replay only when the saved group agrees in full. Any conflict rolls back all new members. Lock the posting groups in the [documented order](../../../system-reference.md) before inserting movements. Mapping posting IDs to 64 groups bounds advisory locks per allocation. Unrelated postings in the same group can wait for one another. Migration 0067 adds tables with explicit read and insert grants. Money-service 0.21.x can run on the resulting schema.

## What we gave up

The comparison waits for independently verified batch membership and account-to-posting evidence. The aggregate comparison continues to operate under the existing decisions.

## When to decide again

When [#687](https://github.com/chrysaor/jaypay-rs/issues/687) adds authenticated statement intake and a shadow comparison, review how to handle a corrected allocation and the evidence needed for cutover.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
