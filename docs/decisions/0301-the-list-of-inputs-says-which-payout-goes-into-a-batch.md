# 0301. The list of inputs says which payout goes into a batch

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

money-service keeps one row of `payout_obligation` for the payout of a payment. A payout that goes into a batch was marked on that row by two columns, `for_batch` and `batch_order`, written in the statement that inserts the row and never changed after it. The mark was also part of what makes two obligations the same, so a request for one payment could not take a payout of a batch and the other way round.

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) hands payouts that the old sender recorded, and never sent, to the batches. Such a payout has its row already. With the mark on the row the handover would update a row of the ledger that nothing else updates, and a receipt of the handover would have no row to point at. The third plan of the cutover, approved on 2026-12-31, asks for a table of its own.

## Options

1. Keep the two columns and let the cutover update them.
2. A table that lists the payouts of the batches, written when the payout is recorded for a batch.
3. A table only for the payouts that are handed over, beside the two columns.

## Decision

Option 2.

- `payout_batch_input` has one row for each payout that goes into a batch, with the merchant and the place in the order. The place comes from the sequence `payout_batch_order` as before, under the same lock of the order of the merchant. money-service may insert and read it and may not change or delete a row.
- The statement that records the payouts of a batch inserts the obligation and its row of the list together, so there is no obligation of a batch without its row.
- Everything that asked the two columns asks the list: the target of a draft, the payments of a draft, the check of a batch against its payouts, the grant and the confirmation of one payment, which refuse a listed payout.
- Whether a payout is listed is no longer part of what makes two obligations the same. A request for one payment is answered as recorded only when the payout is not listed, and a request for a batch only when it is. The answers stay as they were.
- The migration lists every payout that was marked, with the place it had.
- The list holds no reason and no evidence. The handover of the cutover keeps its receipt in a table of its own, which points at the row it inserted.
- The two columns are neither written nor read. They, their constraint and their index are dropped in the last part of the cutover, which the owner approves apart. Until then a row recorded by this release has `for_batch` false, which no code of this release reads. 0.22.0 has no batches and reads neither.
- payment-service settles a payment whose offset took the whole payout by a statement of its own, which does not read `payout` and `payout_payment`.

Option 1 is less code now and leaves the handover as an update without a record. Option 3 leaves two places that say the same thing.

## What we gave up

- The reads of a batch join one more table.
- Migration `0112` makes the table and `0113` lists the payouts that were marked before. They are two, so that the lock the foreign key takes on `payout_obligation` is released before the history is read.
- A release between migration `0088` and `0112` that ran against this schema would not see a payout that this release recorded for a batch. No such release was tagged.

## When to decide again

When the handover of the cutover needs more on a row than the place in the order.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The states](../flow-states.md#batches-of-the-payouts)
