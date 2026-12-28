# An entry without lines stopped the payouts of a test

## What happened

`what_0_22_0_records_and_reads_works_on_this_schema_and_joins_no_batch` failed once in CI with `PAYOUTS_BLOCKED`. The change under test had nothing to do with it.

## Cause

The test played a payout of 0.22.0 with a row of `ledger_entry` and no lines. The scheduled reconciliation of the ledger runs in the same service. On a slow machine it ran between that row and the next payout, found `EMPTY_ENTRY` and blocked the payouts, as it should.

## Fix

The test writes what 0.22.0 writes: the entry, its two lines, the balance of the merchant and the obligation, in one transaction.

## Why the checks missed it

The test ends in a few seconds, so the reconciliation almost never ran in between. Five runs in a row did not show it.

## What changed so it is caught next time

The test asks for a reconciliation right after it wrote the payout and expects `PASS`. A payout that the ledger would refuse now fails every run.
