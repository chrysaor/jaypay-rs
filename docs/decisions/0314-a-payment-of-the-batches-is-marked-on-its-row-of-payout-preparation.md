# 0314. A payment of the batches is marked on its row of `payout_preparation`

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The cutover of the payout sender, [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), ends with a release that drops the tables of the old sender: `payout`, `payout_payment` and `old_payout_handover`. Before the batches are turned on, they have to run without reading those tables.

A run chose its payments with a row of `payout_preparation` without `claimed_at`, and then read the old tables: no row of `payout_payment`, or a row of `old_payout_handover` with `handed_over_at`, [0305](0305-a-handover-is-marked-at-the-payment-before-the-ledger-is-asked.md). The drop of a stale amount read `payout_payment` too. So "this payment was never tried by the old sender, or its payout was handed over" lived only in tables that go away.

Three writers leave a row without `claimed_at`: the quote of a run, the raise of a payment the old sender never tried, [0307](0307-a-payout-the-old-sender-never-tried-is-raised-with-the-mark-of-a-handover.md), and the handover the ledger took, 0305 and [0309](0309-a-recorded-payout-the-old-sender-never-tried-is-handed-over-or-settled.md). 0.22.0 writes such a row as well, for its own prepared payouts, and claims it later. payment-service runs as several instances, and during an upgrade or after going back an instance of before writes beside one of now.

A payment that is wrongly kept out of a batch waits and can be found. A payment that is wrongly taken into one may be paid twice.

## Options

Where the fact is kept:

1. A column of `payment`. 0305 refused it for the handover: 0.22.0 does not know the column and would not keep to it.
2. Ask the ledger at every run. 0305 refused it too.
3. A copy of the attempts of the old sender in a table that stays, read as "no attempt".
4. A column on the row of `payout_preparation`, written by the three writers, read as "of the batches".

For a row that has no value:

5. A default that means "of the batches".
6. No default, and a row without a value is in no batch.

For the rows of before:

7. Leave them and read the old tables for them until the tables go.
8. Set the value once, in the migration, from what the old tables say.

## Decision

Options 4, 6 and 8.

- Payment migration `0080` adds `payout_preparation.batch_source`, null or one of `QUOTE`, `RAISE` and `HANDOVER`. The rows of before are set by a migration of its own, so that no read of `payout_preparation` waits for that work behind the lock of the new column.
- A payment is of the batches when its row has no `claimed_at` and has a `batch_source`. The run reads nothing else to choose, to ask again, to count the payouts without an answer and to drop a stale amount.
- The quote writes `QUOTE` in the statement that sets the amount, under the row lock of the payment. The raise writes `RAISE` and the handover `HANDOVER` in the statement that sets `handed_over_at`, as before. So the mark of a handover and the row it belongs to cannot disagree, and no second write can be lost.
- Migration `0081` sets the value of the rows without `claimed_at`: `QUOTE` for a payment without an attempt and without a row of `old_payout_handover`, `RAISE` or `HANDOVER` for a row that has `handed_over_at`, by whether it carries attempts. A row whose payment has an attempt and no handover, or whose handover is asked or refused, gets none.
- A quote takes only a payment without `payout_started_at`. The old sender sets it when it starts, and the drop of an amount, which needs a payment without an attempt, clears it. Migration `0081` sets it for a paid payment that has an attempt and no amount, from the first attempt, so that no such payment of before is quoted.
- A quote that finds a row without `claimed_at` and without a value writes `QUOTE` on it. This is safe by the rule before: the payment has no amount and was not started, so it has no attempt.
- The old sender writes no attempt for a payment whose row has a `batch_source`.
- The check allows a `batch_source` on a claimed row. 0.22.0 claims with an `UPDATE` that does not know the column, and a check that refused it would end its run.

Option 3 fails open: an instance of before writes an attempt and no copy, and the payment reads as never tried. Option 5 fails open in the same way for a row an instance of before writes. Option 7 keeps the read this decision removes. With option 6 everything an instance of before writes is in no batch until an instance of now marks it.

## What we gave up

- A row that an instance of before writes after the migration, for a payment with an amount, has no value and is in no batch. Before this change a run took it. It is found with [the query of the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#before-the-switch) and has to answer no row before the batches are turned on. The release that drops the old tables has to mark such rows once more before the drop, while it can still read them.
- `HANDOVER` and `RAISE` repeat what `old_payout_handover` says while that table exists. They are written in one statement with it, and after the drop the column is the only place.
- The reconciliation of the merchants, which a run of the batches waits for, still counts the payouts of the old sender in `payout` and `payout_payment`. A run as a whole therefore still needs to read them. That is for the release that drops the tables, with a place that stays for what the old sender paid.
- The refunds, the reads of the payments and the lists of the payouts read the old tables as before.
- A paid payment of before with an attempt and no amount is in no batch and is not handed over, as before. It now has a `payout_started_at`.

## When to decide again

With the design of the release that drops the old tables: what the reconciliation of the merchants and the reads count for the payouts the old sender paid, and the last marking of the rows without a value.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The batches in payment-service](../flow-states.md#batches-of-the-payouts-in-payment-service), [the mark of a handover](../flow-states.md#the-mark-of-a-handover-at-the-payment), [before the switch](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#before-the-switch)
