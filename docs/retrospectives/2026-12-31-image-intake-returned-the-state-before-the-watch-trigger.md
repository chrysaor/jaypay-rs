# Image intake returned the state before the watch trigger

## What happened

In the disposable watch database, a valid daily report left the batch collecting. A direct call to `ingest` with a valid runtime report then returned `sealed` while the batch was still `held`. The rehearsal's health wrapper already read the stored state. The discrepancy affected only the direct return value in the rehearsal.

## Cause

The intake function computed the next state in a local variable. A PostgreSQL trigger changed the row to `held` because the watch coverage was unverified. The function returned the original value of the local variable.

## Fix

The update uses `RETURNING state` to return the state PostgreSQL stored after applying the trigger. See [the watch coverage rehearsal](../runbooks/runtime-image-inventory.md#rehearse-completion-with-watch-and-scan-evidence).

## Why the checks missed it

The watch rehearsal checked the stored state through the health wrapper. Its readback reported the correct hold even when the intake function returned the wrong state.

## What changed so it is caught next time

The regression calls intake directly after submitting the daily report. It checks that both the runtime call's return value and the stored state report the hold.
