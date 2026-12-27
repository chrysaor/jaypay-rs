# A test took the last deletion for the end of the run

## What happened

CI of `main` failed once on the merge of [#1084](https://github.com/chrysaor/jaypay-rs/pull/1084), in a test of money-query-service that the PR did not touch: `a_service_that_forgets_by_itself_starts_the_run_of_the_slot_as_a_worker_under_the_name_of_the_job` read `null` where it expected the result `DONE`. The service was right.

## Cause

The job deletes in batches and each batch is a transaction. The run ends in the batch that finds nothing left, and that is the one after the last deletion. The test waited until no record was left and then read the result of the run at once. Between the two commits the run has no result yet.

## Fix

The test waits until the run has a result.

## Why the checks missed it

The time between the two commits is short. The test passed five times in a row before its PR and in every CI run until this one.

## What changed so it is caught next time

With a pause of half a second between the batches the old test failed with the message of CI and the new one passed. Five runs in a row do not find a gap this short. A test that waits on a worker has to wait for the last thing it asserts.
