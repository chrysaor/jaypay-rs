# The read of the ledger of each merchant took eleven seconds

## What happened

Under 160 payments a second, payment-service logged eleven times that settlement pays nothing out in this run, because `GET /ledger/merchants` of money-service timed out, [#451](https://github.com/chrysaor/jaypay-rs/issues/451). On the ledger the load runs left, 342,724 entries and 714,385 lines, one read took 11.3 seconds without any load, and two of them ran at the same time.

## Cause

The read counts an entry when the number in its key is at most the payment settlement names. It took that number out of `entry_key` with a regular expression for every line of the ledger, also for the lines of wallets and of the bank, which it never sums, and kept all of them in a temporary file it read five times. The sum of the fees alone took 1.2 seconds for 28,937 lines.

## Fix

`ledger_entry.counted_up_to` keeps the number, and the read joins only the lines of the three account types it sums, decision [0122](../decisions/archive/0.17.0/0122-an-entry-keeps-the-number-it-is-counted-up-to.md). The same read took 0.2 seconds with the same answer. In a stack on empty volumes, the build before followed 20 payments a second, failed 367 of 40 a second and skipped three runs of settlement. This build followed 80 a second with a p99 of 0.049 seconds and skipped none.

## Why the checks missed it

The tests of the read wrote a few payments and compared the answer. No check ran it on a ledger with many lines, and `make load` starts on empty volumes.

## What changed so it is caught next time

- Not done: no test fails when a read grows with its table. The time limit for every query and the alerts for an open transaction are [#458](https://github.com/chrysaor/jaypay-rs/issues/458).
- The first try put the column on `ledger_line`, and the test of the takeover from the Java image failed three times of three. That test is why the column is on `ledger_entry`.

## What an operator does with a cluster that ran the code

Nothing. No money was wrong, and settlement pays in its next run.
