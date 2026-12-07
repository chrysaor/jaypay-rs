# A reconciliation wrote nothing after the clock of the database went back

## What happened

`make verify` failed on 2026-12-07 in `merchant_reconciliation.rs` of payment-service, once in the full run and once in six runs of that file alone. A reconciliation that should have found a mismatch listed none, and a mismatch that was gone stayed open, so the payment of that merchant stayed `PAID`.

## Cause

The fix of #325 let a reconciliation write only when no stored run had a later `snapshot_at`, the time of the database when the run read the payments. The order of two runs was read from a clock.

The clock of the Docker VM went back. Its guest agent logged `SyncTime: system time synchronized with host (drift was 2.03s)` every 10 seconds while the host was busy, and the failing run stored `checkedAt` 08:08:16, two seconds after the step of 08:08:14. After a step back the run stored last has a time in the future, and every run until the clock passes it takes itself for the older one and writes nothing.

The same happens in production when NTP steps the clock back, or when the database fails over to a host whose clock is behind: the reconciliation of each merchant writes nothing for as long as the step, with a warning in the log and no alert.

## Fix

`merchant_reconciliation_run.writes` counts the runs stored, payment migration `0027`. A run reads the count in the transaction that reads the payments and writes only when the count is still the same. A run stored since then read its payments before this run could have been stored, so the stored run is never older than the one that is refused. No clock is compared.

A newer run can be refused when an older one was stored between its read and its write. It writes nothing, as before, and the next run stores the state.

## Why the checks missed it

The test of #325 covers a run that read an older snapshot. No test covered a clock that goes back, and on a quiet machine the clock of the VM does not step.

## What changed so it is caught next time

`a_run_after_the_clock_of_the_database_went_back_still_writes_what_it_finds` puts the stored run an hour into the future and expects the next run to store its mismatch. It failed before the fix with the empty list the failing runs showed.

## What an operator does with a cluster that ran the code

Nothing. The code of #325 was not released.
