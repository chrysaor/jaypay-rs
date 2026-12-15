# A reconciliation run could not end after the clock of the database stepped back

## What happened

On 2026-12-15, while pull request 2 of [#686](https://github.com/chrysaor/jaypay-rs/issues/686) was repeated locally, `the_runs_are_listed_and_shown_with_their_findings` answered 500 on `GET /ledger/reconciliation`, and `every_count_is_right_when_nothing_is_shown` failed its read, about once in ten repeats of the two test files. A failed test passed when it ran again on its own. The run model of pull request 1, [#693](https://github.com/chrysaor/jaypay-rs/pull/693), had reached `develop` with it. No user reported it.

## Cause

A run writes `started_at = clock_timestamp()` when it starts, and `ended_at = clock_timestamp()` when its result is kept, when it ends unread and when the sweep marks it abandoned. The check `ledger_reconciliation_run_ends_after_it_starts` refuses an `ended_at` before `started_at`. When the clock of the database steps back between the start and the end, the end is refused, the read is answered as a failure of the store, and an on-demand reconciliation answers 500. The clock of the colima VM steps back every few tens of seconds while `systemd-timesyncd` corrects it, and journald logged "Time jumped backwards" at the second of each failure. A host whose NTP steps its clock back does the same in production.

## Fix

The three statements write `ended_at = greatest(clock_timestamp(), started_at)`. `a_run_ends_when_the_clock_of_the_database_stepped_back_since_it_started` starts two runs, moves their `started_at` two seconds past the clock of the database, keeps the result of one and ends the other unread. It failed on the check before the change and passed five runs after it. The sweep cannot meet the check: it ends only a run whose deadline, which comes after its start, has passed.

## Why the checks missed it

A failure needs a clock step between the start and the end of a run, a window of a few hundred milliseconds. GitHub's runners do not step their clock. The review of every comparison with `now()` on 2026-12-12, in [Four more tests relied on the clock of the database moving forward](2026-12-12-four-more-tests-relied-on-the-clock-of-the-database-moving-forward.md), came before the run model and looked at comparisons, not at a check between two times written by separate statements. The test logs showed only the 500, because the warnings and errors of the service were not printed.

## What changed so it is caught next time

The new test. A test of money-service that fails now prints the warnings and errors logged since it started, through `WarningsOnFailure` of the test support, so the refused check was in the log of the next failure. A check between two times that separate statements write takes the earlier time into the later write.

## What an operator does with a cluster that ran the code

Look for runs that stayed `RUNNING` past their deadline and were then marked `ABANDONED`, or for on-demand reconciliations that answered 500, with the error `ledger_reconciliation_run_ends_after_it_starts` in the log of money-service. Each is a run whose end was refused. Nothing needs to be repaired: the next run reads the ledger again.
