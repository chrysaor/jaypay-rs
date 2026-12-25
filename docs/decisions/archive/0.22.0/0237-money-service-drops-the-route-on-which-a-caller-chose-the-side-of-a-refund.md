# 0237. money-service drops the route on which a caller chose the side of a refund

## Release

0.22.0

## Status

accepted

## Context

[0214](0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md) made payment-service send every refund to `POST /ledger/refund-decisions` and kept `POST /ledger/refunds` of money-service "until a later change of #748, because 0.21.0 may still need it to conclude a refund". This is that change. The owner approved the removal on 2026-12-25.

What the code says about who still calls the route:

- No service of this release calls it. payment-service has one call for a refund, to `POST /ledger/refund-decisions`.
- payment-service 0.21.0 calls it for a first attempt only while `refund_line_authority.mode` of its database is `LEGACY`, and for a repeat only of a refund whose first attempt was sent that way. It reads the mode under a shared lock in the transaction that counts the attempt.
- The turn of 0.21.0 takes that row for update and does not turn while a refund that was sent the earlier way is `REQUESTED` or `NO_WALLET_TO_RECEIVE`. Payment migration `0049` turns only a database in which no refund has an attempt. So a database that was turned by either holds no open refund that 0.21.0 would send to the route.
- payment-service of this release does not start on a database that was not turned. money-service has no such check: it does not see the database of payment-service, and its own `refund_line_authority.by_ledger_since` is null in every database until the first refund the ledger decides, also in a new one.
- No value under `deploy/` or `infra/docker/` sets `PAYMENT_REFUND_LINE_BY_LEDGER`, and a database made with this release is turned by migration `0049`.

The owner was asked whether an environment that was not turned is left, and did not answer before this change.

## Options

1. Keep the route until `refund_line_authority` goes in 0.23.0.
2. Remove the route now, with the branch of the application that took the side from the caller.

## Decision

Option 2.

- money-service has no `POST /ledger/refunds`. A request there answers 404 with an empty body and writes nothing, before and after the ledger decided a refund. `POST /ledger/refund-decisions` and `POST /ledger/refunds/void` are unchanged.
- The codes `PAYOUT_RECORDED` and `REFUNDS_DECIDED_BY_THE_LEDGER` are gone, because only that route answered them. `callers.json` no longer names the route.
- No table and no column is removed. `payment_refund.asked_after_payout` stays null for the refunds that were recorded on the removed route, and every refund of this release keeps what was asked.
- A refund that was recorded on the removed route is answered on `POST /ledger/refund-decisions` with the side it was recorded on, whatever the request asks, and `POST /ledger/refund-records` tells it as before.
- The first request on `POST /ledger/refund-decisions` still sets `refund_line_authority.by_ledger_since`. Nothing of this release reads it. A money-service 0.21.x that runs beside this one in a rollout, or after a rollback, reads it and records nothing on its `POST /ledger/refunds` once it is set.

## What we gave up

- An environment whose refunds were not turned cannot run payment-service 0.21.x next to money-service of this release: each refund is answered 404, payment-service 0.21.0 takes that as no answer, the refund stays `REQUESTED`, and the turn waits for it. No money moves. The way out is money-service 0.21.x, which the [rule for a schema change](../../../../CONTRIBUTING.md#schema-changes) lets run on the schema this release leaves. See [limitations](../../../limitations.md#payment-service).
- An open refund that was sent the earlier way in a turned database, which 0214 names and no turn leaves behind, can no longer be recorded by running payment-service 0.21.0 against this money-service, also while `by_ledger_since` is null. See [the runbook](../../../runbooks/refund-controls.md#a-refund-that-was-sent-before-the-ledger-decided-its-side).
- The tests can no longer make a refund on the side a caller chose through a request. Three of them record it through `POST /ledger/refund-decisions` and then change its rows with SQL to what the removed route wrote, so they show the code that reads such a refund and not the code that wrote it.
- No binary of 0.21.0 was run against money-service of this release. The statements above come from reading the source at the tag `v0.21.0`.

## When to decide again

In 0.23.0, when `refund_line_authority` goes, with `by_ledger_since` and the write that sets it.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [0177](../0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md), [0214](0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md)
