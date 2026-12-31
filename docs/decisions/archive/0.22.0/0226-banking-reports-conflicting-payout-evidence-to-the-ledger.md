# 0226. Banking reports conflicting payout evidence to the ledger

## Release

0.22.0

## Status

proposed

## Context

A contradiction can arrive after the ledger accepts a [receipt](0225-banking-retries-only-the-payout-receipt.md). The posting survives and the confirmed payout has already freed unresolved capacity. Banking can also find a conflict before it can identify a transaction number.

## Options

- Leave the conflict in banking-service. The ledger may continue to treat the payout as resolved.
- Deliver a hold for the original reservation and keep the conflict open in both services.

## Decision

Use the second option. Only a verified direct banking-service request can report a hold. Match the live obligation and the reserved attempt under the locks used for confirmation. A hold committed first blocks confirmation. A later hold preserves the posting and counts the reservation as unresolved again. A retry can acknowledge the same hold. No message grants permission to pay or clears a hold.

## What we gave up

The two commits are separate. After confirmation of A, banking can hold A while the ledger still permits B. A late hold must be accepted even if counting A and B puts usage over a limit. B keeps its original permission. The next grant must pass both limits with A included. This cannot guarantee a hard cap from the instant banking detects a conflict.

## When to decide again

Before enabling delivery, review older rows, mixed versions and the time between commits. Keep dispatch disabled pending a separate decision.

## Links

- [#732](https://github.com/chrysaor/jaypay-rs/issues/732)
- [Hold contract](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/api-contract.md#post-ledgerpayoutsevidence-holds)
- [Stopped cutover](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/payout-sender-cutover.md)
