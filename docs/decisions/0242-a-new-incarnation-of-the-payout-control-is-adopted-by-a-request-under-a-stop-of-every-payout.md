# 0242. A new incarnation of the payout control is adopted by a request under a stop of every payout

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[#748](https://github.com/chrysaor/jaypay-rs/issues/748) asks to decide two things: what becomes of the adoption of a new incarnation after a restore of money-service, and what becomes of the history of the stops in `payout_stop`.

Until now the adoption was one statement that a person typed in the database of payment-service, step 4 of [the recovery](../runbooks/payout-control-incarnation.md). Decision [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) names a request for it as what to decide again, and [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md) left a second incarnation to that statement.

From that statement on payment-service read the control again, and its next run started the payouts that no block held. The runbook asked a settlement manager to stop every payout as soon as the page read the control, or to scale the instances to none. The code allows the other order: a stop goes to money-service while payment-service keeps another incarnation, and only a lift waits for the adoption.

## Options

1. Keep the statement and change the order of the runbook to stop first.
2. A request without a page, which adopts only under a stop of every payout, with the runbook of option 1.
3. Option 2 with a page and the approval of a second person.

## Decision

The owner chose option 2 on 2026-12-25, for these reasons:

- A request that leaves a record takes the place of a statement typed by hand.
- The moment of the adoption must not be the moment the payouts start.
- An approval of a second person would add a state, the adoption that waits for its approval, and no new state is wanted.

What follows from it:

- `POST /settlement/payout-authority/adoption`, for the role `settlement-admin`, see [the contract](../api-contract.md#post-settlementpayout-authorityadoption). No page sends it. No table, column, state or alert is added.
- It adopts only while a stop of every payout that a staff member wrote is open in money-service. A block that the ledger or a reconciliation opened does not count. The payouts start again when a settlement manager lifts that stop.
- It refuses while a merchant whose block payment-service kept at its last read, in `payout_block_read`, has no open block, and names the merchant. Merchants are compared by their number.
- The record is one row of `payout_authority_change` with the change `INCARNATION_ADOPTED`, which keeps the reason, the reference, what the control answered and the rows of `payout_block_read` of before. So `payout_authority` and `payout_authority_change` stay.
- The order of the runbook is: replace the incarnation, stop every payout, let a reconciliation complete, put the stops of the merchants back, adopt, lift the stop, confirm.

What moves to 0.23.0:

- The history of the stops in `payout_stop`, as an archive table or an export, and the field `authority` in the answers of the payout stop go with [#963](https://github.com/chrysaor/jaypay-rs/issues/963). This release still sends `authority`, because the settlement site of 0.21.0 reads an answer without it as the state before the handover. The settlement site of this release no longer requires it.
- `payout_effect_permit` and the fields of `GET /settlement/payout-authority` that tell of the permits go with [#995](https://github.com/chrysaor/jaypay-rs/issues/995).

## What we gave up

- A recovery has two more actions of a person, the stop of every payout and its lift.
- One person sends the adoption, and nothing asks a second one.
- The request has no page. It is sent through the gateway of the settlement site by a person who was given the role for the incident.
- A stop of every payout that was open before the incident is not in `payout_block_read`, so the request cannot tell whether one was lost. The stop it requires stands in its place, and a person decides whether to lift it.

## When to decide again

When a restore of money-service is rehearsed or happens, [#240](https://github.com/chrysaor/jaypay-rs/issues/240), and when #963 and #995 change what `payout_authority` keeps.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [0175](archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md)
- [0210](0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md)
