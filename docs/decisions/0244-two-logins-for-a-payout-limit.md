# 0244. Two logins for a payout limit

## Release

0.23.0 (unreleased)

## Status

accepted, the shape of the limits superseded by [0291](0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)

## Context

Only tests supplied limits. A direct write could race a reservation, lose the reason for a change or reset the round. A missing or zero limit must continue to block new reservations.

## Options

Giving the service permission to set amounts would broaden its authority on every instance. Direct manual updates would leave the lock order and evidence to each operator. Two restricted database functions can share the existing transaction locks and keep the request separate from its approval.

## Decision

A personal login records the reason, evidence reference, both scopes and the observed state. A different login approves the immutable request. Both operations require enforced control, a global staff stop and no deciding run. They take the KRW budget lock before the shared control lock. Separate reads at READ COMMITTED lock the control row, the request and then the limits, global first and merchants in order.

Approval compares the control incarnation and revision, published round, last approval version and previous values. It writes both limits and the receipt in one commit. Replays by the same actor return the stored result. A lower limit preserves past usage. Migration 0084 leaves access closed to the service and operators and supplies no figures.

## What we gave up

Operators need individual logins and an independent review of the saved request. The database cannot identify two accounts held by one person. A change for one merchant invalidates other pending requests because they share the global limit. The currency lock can delay reservations.

## When to decide again

Review before operational access, nonzero limits, a change of control incarnation or a change to the way verified rounds are published. Measure contention under [#734](https://github.com/chrysaor/jaypay-rs/issues/734).

## Links

- [Remaining payout connections](https://github.com/chrysaor/jaypay-rs/issues/995)
- [Shared budget](archive/0.22.0/0203-payout-reservations-share-a-durable-budget.md)
- [Operator procedure](../runbooks/payout-budget-limits.md)
- PostgreSQL 18, consulted 2026-12-25. [Function privileges and search path](https://www.postgresql.org/docs/18/sql-createfunction.html), [session identity](https://www.postgresql.org/docs/18/functions-info.html), [transaction isolation](https://www.postgresql.org/docs/18/transaction-iso.html).
