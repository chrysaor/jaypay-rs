# The outbox read all of its table for each message it took

## What happened

At 320 top-ups a second the outbox of money-service grew to 20,000 messages and 9 to 16 top-ups a second completed, in some runs and not in others, [#450](https://github.com/chrysaor/jaypay-rs/issues/450), [#461](https://github.com/chrysaor/jaypay-rs/issues/461). The money agreed after every run.

## Cause

The claim of `outlast` takes the oldest message of each key. PostgreSQL plans it from the statistics of `outlast_outbox`, and the outbox is empty most of the time. When autovacuum analyzed it while it was empty, the statistics said no rows and no pages, and the plan became a sequential scan with an anti join and a sort. With 20,000 messages waiting that claim took 9 to 20 ms in place of 0.2 to 1 ms, for each message. A slower claim lets more messages wait, and more messages make the claim slower.

Whether a run fell behind depended on the moment the table was analyzed, which is why the same build followed 320 a second in one run and 16 in the next.

## Fix

`outlast` 0.3.0: the sender turns off sequential scans, bitmap scans, sorts, hash joins and merge joins for its own transactions, so the claim uses the indexes whatever the statistics say. It also sends 16 messages at once and writes them in one transaction, decision [0124](../decisions/archive/0.17.0/0124-one-sender-carries-sixteen-steps-of-a-top-up-at-once.md). 320 top-ups a second were followed in three stepped runs of three.

## Why the checks missed it

- The tests of the crate and of the services run on a table with a few rows, where every plan is fast.
- I read the plan of the claim twice by hand and reported it as fast. Both times the statistics were those of a table with rows, and a statement sent by hand is planned at that moment. The comment of 2026-12-10 on #461 that the claim is not the limit was wrong.
- The retrospective of the same day about the comparison of the bank balance names dead rows as what slowed the outbox. They did, and this is a second cause the measurements then did not separate.

## What changed so it is caught next time

- A test of the crate analyzes an empty outbox, lets the sender run, adds 5,000 messages and fails when the sender read a row without an index. Before the fix it read 272,915,720 rows.
- Not done: the same check for the claims of `outlast_deadline` and of the inbox. Nothing was measured there.
- Not done: a run of `make load` that analyzes the empty tables first.

## What an operator does with a cluster that ran the code

Nothing. No message was lost and no money was wrong. A cluster on 0.16.0 that falls behind under load can run `ANALYZE outlast_outbox` while messages wait, which gives the planner the statistics of a table with rows until autovacuum analyzes it empty again.
