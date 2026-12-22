# 0211. payment-service does not start on payout stops that were not handed over

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes the path of the payout stops from before the handover of [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md). Since [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md) a new database does not need that path. A database that decided a payout before the handover, or that is in the middle of one, still does. Once the code of the path is gone such a database would pay nothing and hold no request that gets it out.

## Options

1. This release turns the database by itself when its state allows it.
2. payment-service does not start on it, and names the release and the runbook that hand it over.
3. It starts, pays nothing and logs an error.

## Decision

Option 2. The owner confirmed it on 2026-12-23.

After its migrations and before it takes a request or starts a worker, payment-service ends with an error when its authority is

- `LEGACY` with a row in `payout_stop`, `payout_effect_permit`, `payout_authority_change` or `payout`, logged as `NOT_HANDED_OVER`, or
- `CUTOVER`, logged as `HANDOVER_NOT_ENDED`.

It changes nothing of the authority. The way out is the handover with 0.21.0, whose instances run on the schema of this release. In a rollout the new instances do not become ready and those of 0.21.0 go on paying under the stops they know.

Option 1 keeps the code of the turn for one more release, and 0175 moves an environment only by a decision of its own. With option 3 nobody has to notice.

## What we gave up

- A local stack or a kind cluster that paid out before this release does not start until it is handed over with 0.21.0 or made again.
- When 0.21.0 paid out from a database of payment-service beside a money-service that was new with this release, the handover of 0.21.0 is refused, because the control is enforced already. No request gets such a pair out. See [limitations](../limitations.md#payment-service).
- The check runs at the start only. An instance that started before 0.21.0 wrote its first payout goes on until it starts again.
- The refunds that are still placed by payment-service, and a money-service whose control is not enforced, are not checked here. They are later changes of #748.

## When to decide again

In 0.23.0, when the columns of the handover go and the check with them.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md), [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md)
