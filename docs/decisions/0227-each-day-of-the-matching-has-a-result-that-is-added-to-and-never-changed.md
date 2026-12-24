# 0227. Each day of the matching has a result that is added to and never changed

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

The matching of the lines of the bank with the ledger, [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md) to [0224](0224-a-day-the-pass-cannot-verify-holds-only-itself.md), kept items, matches and pairs, and said nothing of a day. An operator read `cash_item` with SQL, and nothing showed which days wait, which lines are under review or by how much a corrected close of the day of the start differs from the start. That was the next step of [#687](https://github.com/chrysaor/jaypay-rs/issues/687).

On 2026-12-24 the owner chose how JayPay operates, as 0224 records it: the verdict of a closed day stays as it was given, a late correction is an item to review, everything else goes on and nobody picks a new start. The rules of this step were written from that choice. The owner did not answer them one by one:

1. The result of a day stays as it was given. When it comes out different later, a new result is added with the next number, and the reads show the newest one and the first one, and `corrected` when the newest one was computed from another revision of the statement than the first.
2. From `cash_pass.incomplete_day` on no day is judged. The days before it are judged, and the items stay visible.
3. While the start is not the ledger the comparison accepted, no day is judged, and the pass finds out by itself when that ends.
4. A correction of the day of the start leaves the start values as they are. The difference stays visible, and so does the close the bank lists now.
5. A day with an open item under review is not balanced.
6. An item under review counts as the note on late corrections of #687 has it, and a line closed by a pair counts the same way.
7. The evidence of a statement is the time banking-service listed it when it was pinned. It is not named a time of a last check, and a day the pass no longer reads says so.
8. The entry of a confirmed payout to a merchant is an open item and is not counted as balanced. It is open because no flow reserves a payout yet, so nothing matches it with its line.

The owner also set the size of the step: a result for each day and the reads of it, no new alert, and enough kept to count a result again in 0.23.0.

## Options

1. Compute the result at every read, from the items as they are then.
2. Keep one row for a day and change it.
3. Add a row for each result that differs from the one before, in the pass.

## Decision

Option 3, because the owner keeps each verdict as it was given. Option 1 keeps no result as it was given, and option 2 loses the first one.

The pass judges at the end of a look, under its lease, and the reads only show what it kept. A day is `BALANCED` when `gap = 0` and it has no exception, and `DIFFERENCE` otherwise:

`gap = (ledger_balance - ledger_at_start) - ledger_only + bank_only - (bank_close - bank_at_start)`

With a start of 0 in the ledger and 1,000 at the bank, a day on which the ledger holds 370 and the bank closed at 1,300, with one top-up of 70 the bank has not listed: `(370 - 0) - 70 + 0 - (1,300 - 1,000) = 0`, one exception, `DIFFERENCE`. Without the open entry the same balances give a gap of 70.

What the implementer chose, and the reason for each:

- **Where an entry counts.** An entry is inside a day when it occurred before the cut-off and its transaction id is below the watermark of the ledger the comparison accepted for the day, because that is exactly what `ledger_balance` of that row holds. `cash_item` had no transaction id, so money migration `0082` adds `ledger_xid`. A line counts by the day of its statement.
- **A match across the end of a day.** A match or a pair with one side inside a day and the other after it adds the inside side to `ledger_only` or `bank_only` and counts as a timing item, not as an exception. Otherwise a top-up the bank lists a day late would leave a gap on the first day.
- **Which days are judged again.** All days from the first day the pass reads, in one statement at every look that looked at every item. It is the simplest rule, and a day whose figures did not change gets no row. With 37 judged days on a shared developer machine the statement took 3.7 seconds for 1,000,000 items closed by 500,000 matches inside those days, and 1.1 seconds for 1,000,000 open items. It groups the open items and the sides of the matches by the cut-offs and watermarks they lie between, so no item is held against each day.
- **How far the walk read.** A row keeps `walked_through`, the transaction id below which the walk had read every entry, taken from the look itself. A day is judged only when that id has passed the watermark of its accepted ledger.
- **The agreement with the daily comparison.** `SAME`, `STRICTER`, `MISSED` or `NOT_COMPARABLE`. The comparison names the revision banking-service kept, and a pin the sequence of the bank, which are two numberings, so migration `0082` adds `cash_statement_pin.kept_revision`. A day is compared only with the same kept revision, the same cut-off and the first accepted ledger of the day.
- **Why a day waits.** `waitsFor` names `BEFORE_THE_START`, `START_NOT_THE_LEDGER`, `LEDGER_WENT_BACK`, `STATEMENT_NOT_PINNED`, `LINES_NOT_TAKEN`, `LEDGER_NOT_ACCEPTED`, `NOT_JUDGED_YET`, or the reason of `cash_pass` for the days from its day on. A day that waits shows no result, also when it has earlier ones. A stop of the pass that names no day, as when banking-service did not answer, hides no result: the result names the pin and the ledger it was computed from, and the read shows it only while those are the newest.
- **What a read that fails answers.** 503 `CASH_RECONCILIATION_NOT_READ`, never an empty list.
- **Who reads.** Every staff role through the admin console gateway, as with the other reads of the ledger.

The columns of `cash_bridge_result`, and who reads each:

| Column | Read by |
| --- | --- |
| `account`, `currency`, `statement_day`, `number` | The key. The pass reads the newest `number` of a day, the read the newest, the first and all |
| `statement_revision` | The pass and the read, to know whether the result is of the newest pin, and the recount, for the document and the digest of that pin |
| `basis_id` | The same, for the accepted ledger with its cut-off and watermark |
| `ledger_incarnation` | The pass and the read: a result from before a replaced ledger is not shown as the result |
| `walked_through` | The recount in 0.23.0, and the test that no result was given before the walk passed the watermark |
| `outcome`, `gap`, `exceptions` | The read, as the result, and the first result beside the newest |
| `ledger_balance`, `bank_close`, `ledger_at_start`, `bank_at_start`, `ledger_only`, `bank_only` | The read, so a person sees which amount moved, the pass, to know whether a figure changed, and the check constraint that holds `gap` against them |
| `timing_items`, `reviews`, `payouts` | The read, so a difference of timing, of a review and of a payout can be told apart, and the pass |
| `aggregate_outcome`, `aggregate_unexplained`, `aggregate_statement_revision`, `agreement` | The read, and the count of the days the two checks agree on before the matching takes the place of the comparison |
| `judged_at` | The read |

## What we gave up

- `acknowledged`, a count of overdue items, a count of items of another currency and a fingerprint of the items of a day were left out: nothing reads them. Two different sets of items with the same sums and counts are one result.
- The result is as old as the last look that judged, a minute at most while the pass runs.
- A day before the days the pass reads keeps its last result, and a match of two such days is not looked for when a later day is judged.
- A line under review stays under review when the bank lists it again as it was matched, and its day stays `DIFFERENCE` with a gap of 0. Closing a review is a step of a person that does not exist yet.
- Every day with a confirmed payout is `DIFFERENCE` until a flow reserves the payouts and they are matched.
- The lines of a statement the bank corrected since can be read from the table of banking-service and through no endpoint, so a full recount of an old result from the lines is not offered over HTTP. No endpoint was added to banking-service for it.
- The older module `cash_bridge` of the domain, which nothing in the service calls, was left as it is.

## When to decide again

When 0.23.0 counts the results again from their sources, when a person can close a review or a payout is matched, when the admin console shows the days, and before the matching takes the place of the daily comparison.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0201](0201-cash-matching-checks-the-expected-bank-statements.md), [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md), [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md), [0223](0223-two-items-the-bank-has-no-other-side-of-are-closed-by-the-records-of-their-business.md), [0224](0224-a-day-the-pass-cannot-verify-holds-only-itself.md)
