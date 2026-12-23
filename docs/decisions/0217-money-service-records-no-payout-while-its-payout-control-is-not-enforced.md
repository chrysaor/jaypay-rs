# 0217. money-service records no payout while its payout control is not enforced

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes the path of the payout stops from before the handover of [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). In 0.21.0 money-service recorded a payout without a look at its blocks as long as `payout_control.enforced_since` was null, because payment-service still held the stops. [0213](0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md) ended that in payment-service, so nothing holds a stop any more in a database whose control is not enforced. The requests that imported the stops and enforced the control have no caller either.

No environment runs that was used before the handover.

## Options

1. A control that is not enforced keeps letting every payout through.
2. A control that is not enforced refuses every new payout.
3. money-service does not start on such a database.

## Decision

Option 2.

- `POST /ledger/payouts` answers 409 `PAYOUTS_BLOCKED` to a new payout while the control is not enforced. A payout that was recorded before is still answered and confirmed.
- `POST /ledger/payout-blocks/imported`, `POST /ledger/payout-control/handover-reconciliations` and `POST /ledger/payout-control/activation` are removed. The handover is done with both services at 0.21.0, as [the runbook](../runbooks/payout-authority-cutover.md) says.
- What a handover left stays readable: the stop a block came from, the activation in `GET /ledger/payout-control`, and the payouts with the provenance `PRE_ENFORCEMENT`.

Option 1 pays out while nobody holds a stop. Option 3 also stops the payments, the refunds and the top-ups, which do not depend on the control.

## What we gave up

- An instance of payment-service 0.21.0 that was not handed over pays nobody out once money-service is at this release. It goes on when money-service is back at 0.21.0.
- A handover that was begun with 0.21.0 cannot be ended with money-service of this release.
- A lift that 0.21.0 refused during a handover, with the outcome `HELD_FOR_THE_HANDOVER`, answers 500 when it is sent again with the same `commandKey`. `GET /ledger/payout-control/commands/{key}` still shows it. No environment has such a command, so no answer is kept for it.

## When to decide again

When a later release makes `enforced_since` NOT NULL. The refusal has no case left then.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md), [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md), [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md), [0213](0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md)
