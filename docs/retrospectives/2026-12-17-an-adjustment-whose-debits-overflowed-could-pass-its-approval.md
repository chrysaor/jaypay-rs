# An adjustment whose debits overflowed could pass its approval

## What happened

On 2026-12-17 the local review of the adjustment screen of [#583](https://github.com/chrysaor/jaypay-rs/issues/583), [#715](https://github.com/chrysaor/jaypay-rs/pull/715), found that `POST /ledger/adjustments` could record a large adjustment with no second person. The code came with approval by amount in 0.15.0. No user reported it, and nothing shows that it was used.

## Cause

The approval of an adjustment is picked by its amount, the sum of its debits, which `Entry::debits` added with a plain `sum()`. `Entry::postable` checked that the running total of the lines fits and ends at 0, which lines of `+i64::MAX` and `-i64::MAX` in turn do, but not that the debits fit. `[profile.release]` does not check overflow, so in a release build the lines `+i64::MAX`, `-i64::MAX`, `+i64::MAX`, `-i64::MAX`, `+3` and `-3` added up to debits of 1, under every tier, so the gate let the adjustment go on with no approval. Whether the ledger then posted lines that large was not tried in a release build. Debits that wrapped to 0 or less were refused by the check `amount > 0` of `ledger_adjustment` and answered 500. In a debug build the sum panicked.

## Fix

`Entry::debits` adds with `checked_add` and answers nothing when the debits do not fit. `Entry::posting` refuses such an entry as `A_LINE_OUT_OF_RANGE` and `Entry::adjustment` does not build one, while `Entry::found` still loads an entry that is stored, so one written by an earlier release stays readable. An adjustment of such lines answers 400 `INVALID_ADJUSTMENT` and records nothing. `an_adjustment_whose_debits_add_up_past_the_largest_amount_is_refused_and_writes_nothing` and the test of `posting` and `adjustment` failed before the change, the first with the panic of the sum, and pass after it; the test of the approvals passed five runs after it.

## Why the checks missed it

The tests of the adjustment sent amounts at the bounds of the tiers and lines that do not balance, never lines whose debits do not fit. The tests run in a debug build, where the sum panics instead of wrapping, so a test with such lines would have failed but not shown that a release build records the adjustment. The admin console had no screen for adjustments, so the lines were never read with a limit on each amount.

## What changed so it is caught next time

The two tests. An amount that decides who must approve is added with `checked_add`, as the running total of the lines already was.

## What an operator does with a cluster that ran the code

Look for an adjustment whose `amount` in `ledger_adjustment` is less than the positive lines of its entry in `ledger_line` add up to, read as `numeric`. Each one was recorded without the approval its debits asked for. Correct it with an adjustment that a second person and an admin approve.
