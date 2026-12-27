# 0270. The days read are judged from parts of 5,000 inside one transaction

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The look of the cash pass that judges the days read again, [0227](archive/0.22.0/0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md), read every open item and every match and pair of the 37 days in one statement. That statement took 4.8 seconds for a million items and 9.6 for two million, and at four million `DATABASE_STATEMENT_MS` ended it after 10 seconds in every look. Each such look ended with `STORE_FAILED`, the next one ran the same statement, and no day was judged again, see [the measurement](../load.md#the-look-that-judges-the-days-read-again).

`EXPLAIN (ANALYZE, BUFFERS)` at two million items showed no single slow place. The time was spread over sequential scans and hash joins of `cash_allocation`, `cash_allocation_bank`, `expected_cash_movement` and `cash_item`, and over the sorts and sums behind them, so an index would not have ended it.

Three facts made a smaller read possible without another rule of the judgement:

- What a day gets from the items is sums and counts: `ledger_only` and `bank_only` of the open items, and the amounts and the count of the matches and pairs that lie across the end of the day. What one match adds does not depend on another match.
- Every statement that writes `cash_item`, `cash_allocation`, `cash_allocation_bank`, `cash_internal_pair` or `expected_cash_movement` runs in a transaction that holds the row of `cash_pass` first. There are twelve of them, in `cash_allocation.rs`, `inside.rs`, `entries.rs`, `pairs.rs` and `lines.rs`, 0.22.0 has the same twelve under the same lock, and no other service has a grant on these tables.
- The judgement already holds that row from its first statement to its commit.

## Options

- Read by parts inside the one transaction that holds the row, and add the parts in the service.
- Read the whole history of the matches by their primary key. The cost would follow the whole history, not the 37 days.
- One statement that walks `(day, key)`. The planner may sort every match of the account for it, which is the statement that was too slow.
- A cursor over the old statement. It stays one statement under one limit, and the sums would move into the service anyway.
- `REPEATABLE READ`. Not needed, because nothing writes these tables without the row.
- Judge a part of the days in each look. That needs a place to remember how far a look came and a rule for results of different instants, which is new state.
- A larger statement limit for this one statement. It moves the size at which the look fails and keeps the failure.

## Decision

A judgement is one transaction in `READ COMMITTED` that begins with the row of `cash_pass` under the lease, as before, and reads in four kinds of statement:

| Statement | Reads | Part |
| --- | --- | --- |
| The days | The days to judge with their pin, their accepted ledger and their newest row. Once | All |
| The open items | The open items in the order of `item_id` | `A_JUDGEMENT_READS_AT_ONCE`, 5,000 |
| The matches | For one day after another, the matches of the lines of that day in the order of `request_id`, and the matches of earlier lines whose entry is of that day | 5,000 |
| The pairs | The same for `cash_internal_pair`, in the order of `pair_id` | 5,000 |

- The days, their cut-offs and their watermarks are read once and given to every part as three arrays, so every part judges against the same edges. These come from tables that are written without the row of `cash_pass`, which is why they are read in one statement.
- A part returns, for each day, the sums and counts of its items by the SQL the one statement used for all items. money-service adds them for each day as 128-bit integers and then judges, compares with the newest row and adds rows as before.
- A match belongs to exactly one part: to the day of its line, or to the day of its entry when its line is of a day before the first day judged. `request_id` is compared in the `C` collation in the filter and the order alike.
- 5,000 was measured. Up to that number PostgreSQL reads a part through the indexes of the keys, 0.13 seconds for 5,000 matches. From 10,000 on it chose hash joins over the whole tables, 0.5 seconds on a million matches, and the time of a part grew with the tables again.
- Each statement has the limit of a step, `A_STEP_TAKES_AT_MOST`, and of `DATABASE_STATEMENT_MS`. The whole judgement has the limit of the lease, `CASH_PASS_LEASED_FOR`, 180 seconds, and the lease is renewed just before the judgement begins. A judgement that fails or runs out of time rolls back, adds no row and leaves `STORE_FAILED`, and the next look reads from the first part.
- While a judgement reads, no instance can take the pass, match, pair or walk, because each of these begins with the same row. 0.22.0 beside it is held off the same way.

With four million items a judgement took 30.5 seconds and its longest statement 0.12, see [the measurement](../load.md#the-look-that-judges-the-days-read-again). The results of the days are the same rows: `tests/cash_pass/parts.rs` compares them for parts of one, two and three items with one part.

## What we gave up

The whole judgement is slower than the one statement where that one ended: 5.8 seconds against 5.0 for a million items and 12.9 against 9.8 for two million. Its time still grows with the items, by 6 to 8 seconds for each million on the machine of the measurement, and nothing above four million was measured.

The row of `cash_pass` is held for that whole time, 30 seconds at four million items. Nothing of a customer waits for it. Another instance that tries the lease then waits for the lock for `DATABASE_LOCK_WAIT_MS` and does nothing, as it does when the lease is held.

A statement of the matches orders the keys of one day before it takes 5,000, so its time grows with the matches of the largest day, about 54,000 in the measurement. A day with millions of matches was not measured.

The items under review are still read in one statement, as before.

## When to decide again

When a judgement comes near 180 seconds, or when one day holds so many matches that a part of it passes a few seconds. Then the judgement needs a result it can go on from, which is the new state this decision avoided.

## Links

- [#961](https://github.com/chrysaor/jaypay-rs/issues/961)
