# 0228. Banking's first dispatch grant keeps the original control version

## Release

0.22.0

## Status

superseded by [0272](../0.23.0/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md), which grants an open reservation again under the current control version and needs no recovery with the stored one

## Context

A banking instance can stop after it records an attempt or lose the answer to a committed grant. A later instance needs the original control version to distinguish a prepared attempt from a request that belongs to an older gate. A successful reply also needs to identify the exact HTTP call that received it. See [0206](0206-recover-a-prepared-payout-without-repeating-permission-to-send.md).

## Options

- Read the current control version during recovery. An older attempt could then request its first grant after a later stop and lift.
- Store the original control version with the bank attempt and require it on recovery.

## Decision

Store the original control incarnation, control revision and obligation revision in the same insert as the bank attempt. An ordinary repeat stays inquiry only. Trusted recovery can compete for the first grant using the stored version. Attempts without a stored version cannot use this recovery path.

Only a verified direct banking-service request reaches the ledger grant handler. The ledger applies the locks and budget checks in [0206](0206-recover-a-prepared-payout-without-repeating-permission-to-send.md). The client checks the attempt key and a fresh call ID on the reply. Uncertain replies lead to inquiry. Banking checks for conflicting evidence, a recorded transfer or delivery and an open case before requesting permission and again before accepting a grant. If it cannot rule these out, it keeps any committed reservation and only inquires. The last check cannot fence an actual transfer. Dispatch stays off.

## What we gave up

Older attempts require separate reconciliation. The new client and receiver are available in isolation for tests with a simulated bank. The running services leave the route unregistered and the existing permits in place.

## When to decide again

Review production use after the stopped cutover rehearsal and the load and recovery work. Keep the approved limits at zero until the owner approves activation.

## Links

- [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [#732](https://github.com/chrysaor/jaypay-rs/issues/732)
- [#733](https://github.com/chrysaor/jaypay-rs/issues/733)
- [#734](https://github.com/chrysaor/jaypay-rs/issues/734)
- [Dispatch grant contract](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/api-contract.md#post-ledgerpayoutsdispatch-grants)
