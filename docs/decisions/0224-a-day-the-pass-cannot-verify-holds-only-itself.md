# 0224. A day the pass cannot verify holds only itself

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md) stopped the pass at the first day it could not verify and pinned no later day. A correction of the day of the start, or of a pinned day before the watched days, stopped it with `FINAL_DAY_CORRECTED`, and nothing moved it on. To get out, [#942](https://github.com/chrysaor/jaypay-rs/pull/942) let a person set a new start and kept the starts in generations.

On 2026-12-24 the owner chose how JayPay operates instead, in [#687](https://github.com/chrysaor/jaypay-rs/issues/687): the verdict of a closed day stays as it was given, a late correction of the bank is an item to review, everything else goes on, nobody picks a new start, and #942 is dropped. The owner's reason was that JayPay is the payment provider and decides how it operates, that rebuilding the past for each bank and card company would be very hard, and that the code which restores the past had to stop growing.

## Options

1. Keep 0221 and add a way for a person to set a new start, #942.
2. Judge each day by itself. A day that cannot be verified holds only itself, a correction of any day is a new pin, and what does not join waits only in the sums.

## Decision

Option 2.

- A statement is pinned when it is the listed document, was read whole and adds up by itself. Whether it opens with the close of the day before is no condition of the pin. A corrected statement is a new row, of whatever day: a watched day, an older one or the day of the start.
- A day that cannot be verified is held alone: its old pin stays, its lines are neither taken nor matched, and the other days are read, pinned and matched.
- Whether each day opens with the close kept of the day before is computed at every look from the newest pins and is not stored. The first day that does not, or the earliest held day when that is earlier, is `cash_pass.incomplete_day`. Up to the day before it every day is pinned as listed and follows the day before. From it on only a sum over the days waits. A day that does not follow keeps its pin and its lines are matched.
- The days read begin a month and the watched days before the last pinned day, or the day before `incomplete_day` when that is earlier, so a day that stopped the pass stays among them until it is settled.
- `cash_genesis` is never changed. A correction of the day of the start is pinned, no line of that day becomes an item, and the difference between the close of the start and the corrected close stays to be shown.
- `START_NOT_THE_LEDGER` holds no day. The entries are items by the cut-off and the watermark of the start, not by its balance, so the statements are read, pinned and matched, and only the sums wait.
- `FINAL_DAY_CORRECTED` is no longer a reason. The pass decides nothing about a balance. The daily comparison still does.

The owner was told of the last two points and of the reading they follow from, and did not answer them one by one.

No table, column, state, alert, gauge or endpoint is added. Money migration `0081` takes `FINAL_DAY_CORRECTED` out of the check constraint of `cash_pass.incomplete_reason` and names a row that has it `CHAIN_NOT_VERIFIED`, which the next look replaces.

## What we gave up

- A transaction number that two days name in one look was refused when a chain of days was verified together. Now each day is verified alone, the number is one item, of the day taken last, and the other day shows as a difference between its pin and its items.
- A correction is seen only inside the days read, and only when banking-service lists it, which it asks the bank for only on the last `BANKING_STATEMENT_RECHECK_DAYS` days. A correction outside of them is not promised to be seen.
- `cash_pass` names one day and one reason. A later held day shows only after the earlier one is settled, and `START_NOT_THE_LEDGER` only while no day is named.
- The days read grow by a day each day while a day stays held, because the list and the pins are read from the day before it.
- A day that does not follow is matched from a statement the bank may still issue again. A line that changes then is reviewed, as [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md) has it.
- Nothing shows the sums that wait or the difference at the start yet. That is the next step of #687.

## When to decide again

When the screen and the totals of #687 show what waits, when a real bank is connected, and before the matching takes the place of the daily comparison.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687), [#942](https://github.com/chrysaor/jaypay-rs/pull/942)
- [0201](0201-cash-matching-checks-the-expected-bank-statements.md), [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md), [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md), [0223](0223-two-items-the-bank-has-no-other-side-of-are-closed-by-the-records-of-their-business.md)
