# A late test result could change the next time

## What happened

When we replayed the [CI log of #857](https://github.com/chrysaor/jaypay-rs/actions/runs/50974042852) for [#860](https://github.com/chrysaor/jaypay-rs/issues/860), the tool gave bank_balance zero seconds. Its 187 tests ran in 377.66 seconds. A refresh from that log could put too much work on one runner. All tests still ran.

## Cause

Cargo wrote the start of bank_balance before the runner recorded the result of the unit tests. The tool ended the current measurement at the first result it saw.

## Fix

For each job the tool pairs starts and reported durations in order. Unit and doc tests keep their place in both lists. Only integration tests supply weights. When a duration is missing among reported durations or the counts differ, the job supplies no new weights. Logs without reported durations still use timestamps.

## Why the checks missed it

The fixtures put the events in order and omitted the durations that the test harness prints.

## What changed so it is caught next time

The tests replay late unit and integration results, incomplete logs and a genuine zero after rounding.

## What an operator does with a cluster that ran the code

No cluster action is needed. Use the [test instructions](../testing.md) for the next refresh.
