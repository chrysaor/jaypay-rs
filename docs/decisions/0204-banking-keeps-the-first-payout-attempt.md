# 0204. Banking keeps the first payout attempt

## Release

0.22.0

## Status

proposed

## Context

A retry after an uncertain result must keep the original payout destination. Account IDs are allocated in blocks, so the highest registration ID can differ from the last committed registration when two instances register accounts. [#731](https://github.com/chrysaor/jaypay-rs/issues/731)

## Options

1. Resolve the current destination on every request.
2. Record the first attempt and its destination registration before requesting permission to dispatch.

## Decision

Use option 2 in the PostgreSQL test path. A first attempt binds one payment and one attempt key to a merchant, a positive KRW amount and an account registration ID. The record is immutable and stores only the registration ID for the destination.

Use the existing member registration lock before checking the destination. The greatest registration ID and the account named by the last change must agree with the requested registration. Require a valid account with populated bank and account fields and reject missing or conflicting history. Refuse new attempts whose key already appears in a committed bank transfer. An exact repeat can only inquire and keeps the original registration after an account change.

## What we gave up

A disagreement between the account records delays a first attempt until the records agree. Tests use a separate attempt table that grants no dispatch permission and creates no pending transfer. The generic transfer writer can still commit the same key after this check because it does not share the lock or the unique constraint. Keep the two paths disconnected. Migration 0012 adds the table. Application rollback retains the record.

## When to decide again

Before connecting this path to dispatch, bind the attempt to the money-service reservation and authenticated identities, and fence the generic transfer path and older senders.

## Links

- [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [0203](0203-payout-reservations-share-a-durable-budget.md)
