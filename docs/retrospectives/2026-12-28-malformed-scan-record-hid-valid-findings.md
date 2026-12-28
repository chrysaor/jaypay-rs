# A malformed scan record hid valid findings

## What happened

An offline rehearsal supplied a valid daily finding and a malformed record in the same batch. The command reported an incomplete result with zero blocking findings. When the same finding appeared in a running image report, the comparison counted it as a finding unique to a running image.

## Cause

A single malformed record stopped processing of the batch. The normalized notice comparison lost its results. The Trivy report comparison replaced the entire daily batch with an empty list and lost the valid daily findings.

## Fix

Reject malformed records individually and mark the comparison incomplete. Keep counting valid records from both sources. See [the operator procedure](../runbooks/runtime-image-inventory.md#compare-daily-and-running-image-findings).

## Why the checks missed it

The tests verified that malformed input made the comparison incomplete. The Trivy report tests checked that a valid running image finding survived bad daily input. No test combined malformed daily input with a valid daily finding that still had to count.

## What changed so it is caught next time

The regression tests mix valid and malformed records in either order and include identical retries. They check that valid daily findings still block, shared findings still count once and the result stays incomplete.
