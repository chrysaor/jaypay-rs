# 0327. The old tables go in two releases, and each drop refuses a database with open work

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

The tables of the old top-ups and of the payouts of one payment were to be dropped in 0.24.0, see [0252](archive/0.23.0/0252-the-code-kept-for-0-21-0-is-gone-and-a-database-that-was-not-handed-over-is-refused-before-its-tables-are-dropped.md) and [0325](archive/0.23.0/0325-a-merchant-is-paid-by-batch-and-in-no-other-way.md). 0.23.0 still reads some of them. payment-service reads five at every start, money-service reads `top_up_retirement` at every start, and its cash comparison, its rounds and the approval of a limit read six more. The previous release has to run on the schema a release leaves, so dropping those now would keep 0.23.0 from starting after a rollback.

A migration runs before the service starts. A drop that asks nothing would delete the records of old top-ups that were never retired before the start check of money-service could refuse the database.

## Options

- Drop every table in 0.24.0 and name 0.24.0 the oldest release to go back to. No environment holds old data, but the rule about the schema would be broken on purpose.
- Keep every table until 0.25.0. One release drops them all, and 0.24.0 keeps 13 tables that nothing uses.
- Drop in 0.24.0 what 0.23.0 does not use, and the rest in 0.25.0.

## Decision

The third, approved by the owner on 2027-01-01. 0.24.0 deletes the old code and 13 tables:

| Service | Dropped in 0.24.0 |
| --- | --- |
| banking-service | `old_payout_sender_closure`, `payout_cancellation_delivery`, `payout_evidence_case`, `payout_movement_delivery` |
| wallet-service | `old_top_up_copy`, `handover_comparison` |
| money-service | `top_up_admission`, `wallet_recharged_set_aside`, `refund_line_authority`, `single_payout_grant_closure`, `payout_handover`, `payout_limit_request`, `payout_limit_receipt`, and the functions that changed the limits of the payouts sent one by one |

Their rows are kept nowhere else.

Each migration first looks for open work and raises an error when it finds some, so the transaction leaves every table and row:

- money-service: the old top-ups were not retired, or a limit of the payouts sent one by one is above zero, because the functions that lower it go too.
- banking-service: the ledger did not take an answer of the bank about a payout of one payment.
- wallet-service: the copy of the old top-ups was not certified.

The check of money-service at its start is deleted. Its migration refuses the same database earlier, and the service does not start on a schema that is not migrated.

## What we gave up

The history of the two limit functions and of the closures is gone. An environment that was refused goes back to the release that ends the work, which takes longer than a repair in place.

## When to decide again

When a database is refused by one of the checks and the release that ends its work can no longer run.

## Links

- [#963](https://github.com/chrysaor/jaypay-rs/issues/963)
- `tests/old_tables_dropped_in_0_24_0.rs` of banking-service, money-service and wallet-service
