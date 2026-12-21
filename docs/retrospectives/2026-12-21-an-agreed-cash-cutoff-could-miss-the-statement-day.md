# An agreed cash cutoff could miss the statement day

## What happened

In a regression test for [#687](https://github.com/chrysaor/jaypay-rs/issues/687), the bank and ledger fixtures both used zero balances and a cutoff one nanosecond before the statement day ended. The bridge returned `Balanced`. It returned the same result for the last representable date, which has no following day.

## Cause

The bridge compared the two supplied scopes. It did not check the shared cutoff against the statement day.

## Fix

The bridge derives the expected cutoff from the next midnight in the statement domain’s UTC+09:00 calendar. A different cutoff or a date without a successor yields `Incomplete`.

## Why the checks missed it

The earlier tests checked that the two scopes agreed. They lacked a case where both sides agreed on the same invalid cutoff.

## What changed so it is caught next time

The tests cover a shared cutoff just before or after midnight, a cutoff on the wrong day and a date without a successor. Equivalent UTC and UTC+09:00 instants still close leap day and year end.

## What an operator does with a cluster that ran the code

The defect occurred in domain fixtures. The bridge has no live caller.
