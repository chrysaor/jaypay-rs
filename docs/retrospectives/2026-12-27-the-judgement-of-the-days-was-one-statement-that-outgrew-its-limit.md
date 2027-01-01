# The judgement of the days was one statement that outgrew its limit

## What happened

The look of the cash pass that judges the days read again did not end on a table of four million items. `DATABASE_STATEMENT_MS` ended its statement after 10 seconds, the look ended `Incomplete` with `STORE_FAILED`, and each later look ran the same statement to the same end, so no day was judged again. A measurement found it on 2026-12-27, before the matching decides the reconciliation of the bank, [#961](https://github.com/chrysaor/jaypay-rs/issues/961). No environment held that many items, no result was wrong, and the results that were kept stayed as they were. See [the measurement](../load.md#the-look-that-judges-the-days-read-again).

## Cause

The judgement read every open item and every match and pair of the 37 days in one statement, 4.8 seconds for each million items. A statement has one limit whatever it reads, and nothing in the pass made the next look smaller, so past about two million items the look failed for good.

The limit was known and written down: [limitations.md](../limitations.md) said since 0.22.0 that a judgement over 10 seconds is given up at every look until the items are fewer. It was accepted with a measurement of a million items and no size at which it would begin.

## Fix

The judgement reads the open items, the matches and the pairs in parts of 5,000 inside the transaction that holds the row of `cash_pass`, and adds the sums of the parts for each day, decision [0270](../decisions/archive/0.23.0/0270-the-days-read-are-judged-from-parts-of-5000-inside-one-transaction.md). The longest statement at four million items took 0.12 seconds and the judgement 30.5. The rules of the judgement and its results did not change.

## Why the checks missed it

`make verify` runs the tests of the pass on a few items, where the one statement takes milliseconds. The test that measures the judgement on many items, `cash_pass measured`, runs only when someone asks for a size, and its first form asked for one look and so measured nothing at a million items and more.

## What changed so it is caught next time

`tests/cash_pass/parts.rs` runs in `make verify`. It judges days with open items, matches and pairs across days and an item under review in parts of one, two and three items and compares every row of every result with those of one part, on a scene and on days made from seeds. It also fails when a judgement that is stopped in a part of the matches is not inside such a part, which is how it failed on the one statement.

That keeps the judgement in parts. It does not measure a size: the time of a judgement on millions of items is still found only by running `cash_pass measured`, and [limitations.md](../limitations.md) names what was measured and what was not.
