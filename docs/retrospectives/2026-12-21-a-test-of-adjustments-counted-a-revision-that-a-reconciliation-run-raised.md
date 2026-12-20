# A test of adjustments counted a revision that a reconciliation run raised

## What happened

On the back-merge of release 0.21.0, PR [#799](https://github.com/chrysaor/jaypay-rs/pull/799), `copies_of_one_request_sent_at_once_record_one_adjustment_and_count_it_once` of money-service failed with the revision of `payout_control` two above the one it read, where it expected one, [#800](https://github.com/chrysaor/jaypay-rs/issues/800). The same commit had passed on the release branch. Nothing was logged in the test or beside it. The service did what it is built to do. The test counted more than it meant to.

## Cause

The revision of `payout_control` moves for a correction and also for a reconciliation run: a scheduled run that ends without a read, one swept after its deadline, one that finds a mismatch, and one that closes a gap. Each such run raises the revision and records a `payout_block_event` with its `run_id`. The test server reconciles every 200 ms, and its reconciliation pool has three connections and waits one second for one. When a new connection takes longer than that on a loaded runner, the run ends as busy without a log line, and it raises the revision beside the correction the test sent. The tests of `adjustment_requests.rs` compared the whole revision, so they counted the run as a second correction.

The cause was reproduced on purpose twice: once by refusing new connections of `money_service` and ending the open ones, which ended a run as `FAILED` and raised the revision from 1 to 3, and once, in the test that stays, by leaving a scheduled run past its deadline for the sweep.

## Fix

The tests of `adjustment_requests.rs` count the revisions of the corrections: the revision of `payout_control` less the revisions that a run raised, read from `payout_block_event`. A new test leaves a scheduled run past its deadline, sends 16 copies of one correction, waits for the sweep to raise the revision, and checks that the correction is counted once. It failed with the old count and passed five runs of the whole file with the new one.

## Why the checks missed it

The test passed whenever no run ended badly within its window, which is every run on an idle machine. It needs a connection slower than one second or a run past its deadline while the test runs, which only a loaded runner gave.

## What changed so it is caught next time

A test that compares the revision of `payout_control` around a correction uses the count of the corrections, and the new test keeps a run raising the revision inside the window of one.

## What an operator does with a cluster that ran the code

Nothing. Only a test changed.
