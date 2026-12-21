# A late bank answer could replace a committed statement

## What happened

Three tests reproduced races in bank statement reconciliation. A delayed recheck replaced revision 2 with the contents of revision 1. A delayed first answer to a manual request created a second revision after another instance had saved the first. Two concurrent rechecks of the same unchanged statement counted twice. [#687](https://github.com/chrysaor/jaypay-rs/issues/687)

## Cause

Each instance fetched the statement before taking the reconciliation lock. When the lock became available, the store could accept the answer even if another instance had already finished that work.

## Fix

A recheck carries the revision and recheck count from the query that selected the day. After taking the lock, the store discards its answer if either value has changed. A delayed first answer to a manual request uses the revision already saved by another instance. If the first committer saw an earlier version at the bank, the next eligible scheduled recheck can pick up the correction.

## Why the checks missed it

The existing concurrency test covered scheduled work on days that had yet to be reconciled. The tests of corrections sent each recheck after the previous one finished.

## What changed so it is caught next time

The regression tests pause one instance after its bank read and let another instance commit before resuming the first. They cover a scheduled correction, an unchanged scheduled recheck and an initial manual request.

## What an operator does with a cluster that ran the code

During a rolling update an older instance can still replace a correction. When the log reports `Concurrent bank answers differ`, compare the saved revision with the bank immediately. The first commit can contain the older answer, and on the last eligible day there may be no further scheduled read. If a statement appears to revert after a correction, compare the revisions and their differences on the Bank statement page against the source bank record. Check the next eligible recheck for the corrected statement. For a day outside the recheck window, investigate the discrepancy before relying on the saved statement.
