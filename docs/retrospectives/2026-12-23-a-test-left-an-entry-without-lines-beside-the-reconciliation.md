# A test left an entry without lines beside the reconciliation

## What happened

CI of `develop` failed on 2026-12-23 after the merge of [#894](https://github.com/chrysaor/jaypay-rs/pull/894), a change of a page and its documents. `a_payout_key_written_with_a_leading_zero_is_kept_apart_and_takes_the_place_of_no_payment` of money-service expected 200 for a payout and got 409 `PAYOUTS_BLOCKED`. The code of the payouts was right. Only the test was wrong.

## Cause

The test writes a ledger entry with a key like `payout:07` and no lines, and then records a payout. An entry without lines is a mismatch of the ledger, and the tests of money-service run the scheduled reconciliation every 200 milliseconds. When a run came between the two steps, it opened the block it should open.

The test is from 2026-12-18. Since [#883](https://github.com/chrysaor/jaypay-rs/pull/883) a new database enforces the payout control, so the block refuses the payout. Before that the same run changed nothing the test saw.

## Fix

The entry has two lines that balance. The reconciliation passes, and the key is still the only thing wrong with it.

## Why the checks missed it

The step between the entry and the payout is short, so the test passed in most runs, in those of [#883](https://github.com/chrysaor/jaypay-rs/pull/883) too.

## What changed so it is caught next time

Nothing finds such a test by itself. With a wait of two seconds before the payout, the test failed before the fix and passes after it. Of the tests in the same file that write an entry without lines, no other records a payout after it.
