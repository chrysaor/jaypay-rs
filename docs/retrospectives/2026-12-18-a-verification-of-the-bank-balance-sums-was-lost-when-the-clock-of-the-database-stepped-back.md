# A verification of the bank balance sums was lost when the clock of the database stepped back

## What happened

While [#572](https://github.com/chrysaor/jaypay-rs/issues/572) was worked on, `money-service --test bank_balance` failed about once in 10 to 15 runs on a local Docker VM. A verification of the sums of the bank balance ended as `StoreFailed`, and its result was not kept. The code had been on `develop` since the verification was added with money migration `0038`.

## Cause

The verification reads its start with `clock_timestamp()` when it reads the kept sums, and writes its end with `clock_timestamp()` in the statement that keeps the row, seconds later. The check `bank_balance_sum_verification_ends_after_it_starts` refuses a row whose end lies before its start. The VM had two time sources that stepped its clock back and forth by about 2 seconds every 32 seconds, so a run that met a step back wrote an end before its start, and the check refused the row. NTP can step the clock of a production host back too, more rarely and by less.

`ledger_reconciliation_run` had the same shape and was fixed in [#695](https://github.com/chrysaor/jaypay-rs/pull/695) by writing its end as `greatest(clock_timestamp(), started_at)`, see [its retrospective](2026-12-16-a-reconciliation-run-could-not-end-after-the-clock-of-the-database-stepped-back.md). The verification of the sums was left to #705.

## Fix

The verification writes its end as `greatest(clock_timestamp(), started_at)`, and the check stays. A test makes `clock_timestamp()` of the database go back five seconds at each call, through a function of the same name in `public` ahead of `pg_catalog` in the search path, and the verification is kept with its end equal to its start. The test failed with `StoreFailed` before the change and passed five runs after it.

## Why the checks missed it

A failure needs the clock to step back between two statements of one run. A runner of CI keeps its clock in step, and no test moved the clock of the database.

## What changed so it is caught next time

Every row of money-service whose check compares an end with a start now writes the end with `greatest`, and a test moves the clock of the database back for each of them.

## What an operator does with a cluster that ran the code

Nothing. A verification that was lost was not kept, so nothing wrong was stored, and the next verification runs as before.
