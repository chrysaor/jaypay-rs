# A default of a column kept the real clock in a test

## What happened

CI of `main` failed after [#1142](https://github.com/chrysaor/jaypay-rs/pull/1142) with dozens of tests of `payout_batches`. The same commits had passed on the PR two hours before. Every failed test waited for the job that posts the payments of a batch, and the job never started.

## Cause

`payout_batch_work.queued_at` came from the default of its column, `clock_timestamp()`. The tests move the clock of the database to noon in Tokyo by a function of the same name in `public`. A statement of the service finds that function, but a default was bound to the one of PostgreSQL when the migration ran. So the job read the moved clock and compared it with a time of the real clock.

Before noon in Tokyo, which is 03:00 UTC, the real time was in the past of the moved clock and the work was due. After it the work was queued in the future, so it was not due. In production both are one clock, so no payment waited because of this.

## Fix

The statement that queues the work names `queued_at` and `served_at` with `clock_timestamp()`. The test of the paused job started its run at the time of the machine and now takes the time of the database.

One test failed in the same run for another reason. `the_steps_that_pay_a_merchant_of_many_payments_are_timed` ends the scheduled reconciliation of the ledger to start one with the timing of production. When it ended one in the middle, its run stayed `RUNNING` for up to 30 seconds and the test waited 10. The test now ends that run itself.

## Why the checks missed it

Every run of the PRs that added the job started between 15:00 and 03:00 UTC, when noon of the day in Tokyo is still to come.

## What changed so it is caught next time

`the_payments_are_due_by_the_clock_the_job_reads` moves the clock to the day before, so a time of the real clock is in its future at every hour of the day.
