# The settlement site assumed who controlled payout stops

## What happened

In tests for [#832](https://github.com/chrysaor/jaypay-rs/issues/832), a manager could see the commands of payment-service when the payout stop response omitted the authority. A failed refresh also left the commands from the previous read visible.

## Cause

The page treated a missing authority as `LEGACY`. The single stop and the merchant list shared a schema because individual merchant rows can omit the authority. After a refresh failed, the query retained the previous data. An unknown authority passed the string check and replaced the previous read, which discarded the key for an unanswered command.

## Fix

Accept only `LEGACY`, `CUTOVER` or `MONEY` in the single stop response and hide commands when a read fails. Keep the state of an unanswered command while the controls are hidden so a retry after recovery can use its original key.

## Why the checks missed it

The fixtures omitted the authority even when the tests expected payment-service to control stops. The retry test always returned a valid read after a failed command.

## What changed so it is caught next time

Tests cover a missing or unknown authority. Another test submits a command, loses the reply, encounters a network failure and then reads an unknown authority in a successful HTTP response. The next valid read lets the manager retry with the original key. Merchant rows without an authority remain valid.

## What an operator does with a cluster that ran the code

Check which service controls the stops and confirm the result of any unanswered command before acting again. The tests reproduced the display error without sending a command to a live service.
