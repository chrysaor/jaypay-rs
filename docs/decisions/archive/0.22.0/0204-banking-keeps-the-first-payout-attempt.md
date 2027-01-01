# 0204. Banking keeps the first payout attempt

## Release

0.22.0

## Status

accepted, the comparison of the requested registration with the greatest id and the last change superseded by [0278](../0.23.0/0278-banking-service-chooses-the-account-of-a-payout.md): the request names no account, and the attempt takes the account of the last change

## Context

A retry after an uncertain result must keep the original payout destination. Account IDs are allocated in blocks, so the highest registration ID can differ from the last committed registration when two instances register accounts. [#731](https://github.com/chrysaor/jaypay-rs/issues/731)

## Options

1. Resolve the current destination on every request.
2. Record the first attempt and its destination registration before requesting permission to dispatch.

## Decision

On 2026-12-23 the owner accepted option 2 for the existing PostgreSQL test path only. A first attempt binds one payment and one attempt key to a merchant, a positive KRW amount and an account registration ID. The service never updates or deletes this record. It stores only the registration ID for the destination.

Use the existing member registration lock before checking the destination. The greatest registration ID and the account named by the last change must agree with the requested registration. Require a valid account with populated bank and account fields and reject missing or conflicting history. Refuse new attempts whose key already appears in a committed bank transfer. An exact repeat can only inquire and keeps the original registration after an account change.

## What we gave up

A disagreement between the account records delays a first attempt until the records agree. Tests use a separate attempt table that grants no dispatch permission and creates no pending transfer. At acceptance, a generic transfer could still commit the same key after this check. Keep the two paths disconnected. Migration 0012 adds the table. Application rollback retains the record.

The owner approved a follow-up forward migration under [0206](0206-recover-a-prepared-payout-without-repeating-permission-to-send.md) to remove the `payout_attempt_is_kept` trigger and its function. Keep migration 0012 and existing attempt records as history. After that migration a database role with write privileges can change the row directly. The service must preserve the attempt identity and destination.

The #731 follow-up serializes both writers on the request ID before taking the member lock or checking the other table. PostgreSQL releases the advisory lock on commit or rollback. A separate statement at read committed sees the preceding winner. Hash collisions cause waiting only. The full ID decides ownership. An existing overlap blocks both the attempt and ordinary inquiry, which can otherwise cancel a bank request. Older writers bypass this protection. Follow the [stopped cutover](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/payout-sender-cutover.md) before relying on it.

## When to decide again

Before connecting this path to dispatch, bind the attempt to the money-service reservation and authenticated identities, and fence the generic transfer path and older senders.

## Links

- [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [0203](0203-payout-reservations-share-a-durable-budget.md)
