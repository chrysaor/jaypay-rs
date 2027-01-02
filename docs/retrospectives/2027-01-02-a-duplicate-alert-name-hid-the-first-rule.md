# A duplicate alert name hid the first rule

## What happened

At `f73004a2`, a local regression check appended a second `WorkerPanicked` rule to its fixture. The first rule checked a 10-minute window and the second checked a five-minute window. The alert inventory check reported no problems.

## Cause

The verifier keyed parsed rules by name. Inserting the second rule replaced the first before validation. The documentation table still had a matching name and severity.

## Fix

Count rule definitions before checking the inventory. Reject duplicate names and require each alert to appear in exactly one of the ten operator areas.

## Why the checks missed it

The fixtures exercised severity, service labels and documentation coverage using unique rule names.

## What changed so it is caught next time

A regression test repeats the name with a different expression. Area tests cover omissions, duplicates and names with no rule. The gate self-test removes `WorkerPanicked` from the area inventory and requires the verifier to report it.
