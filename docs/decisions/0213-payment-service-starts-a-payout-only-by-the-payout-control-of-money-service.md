# 0213. payment-service starts a payout only by the payout control of money-service

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes the path of the payout stops from before the handover of [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md) gave a new database the control, and [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md) keeps this release from starting on a database that was not handed over. 0211 checks at the start only, so an instance that runs already could still find the state of before the handover when 0.21.0 writes its first payout beside it.

## Options

1. An instance that runs already keeps the old path until it starts again.
2. Every new payout asks the control of money-service, and any other state starts none.

## Decision

Option 2. The owner confirmed it on 2026-12-23.

- A payout, a further attempt and an action of a person start only when `payout_authority` is `MONEY` and money-service answers a control that is in force. Otherwise a run ends as `CONTROL_UNREAD` and an action answers 503 `PAYOUT_CONTROL_NOT_READ`.
- The permit before an entry in the ledger and before a send to the bank is given only while the state is `MONEY`, read under a lock in the transaction that writes the permit.
- A payout that was sent before is still asked about and confirmed.
- payment-service writes no stop for a ledger that does not reconcile. The run pays nothing, and money-service opens its own block.

Option 1 keeps two ways to decide a payout, and the code of the first is what #748 removes.

This replaces what 0211 says about an instance that started before 0.21.0 wrote its first payout: it starts no new payout from then on.

## What we gave up

- When 0.21.0 pays out for the first time beside this release, from a database that adopted no control, the instances of this release start no payout and do not start again until 0.21.0 ended the handover.
- `payout_effect_permit` stays until the permission of [#731](https://github.com/chrysaor/jaypay-rs/issues/731) keeps the same evidence.

## When to decide again

When the permission of #731 replaces the permit.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748), [#731](https://github.com/chrysaor/jaypay-rs/issues/731)
- [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md), [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md), [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md)
