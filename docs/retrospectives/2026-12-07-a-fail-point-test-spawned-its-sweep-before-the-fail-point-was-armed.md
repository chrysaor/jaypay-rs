# A fail point test spawned its sweep before the fail point was armed

## What happened

The CI of a pull request that changes remittance-service only failed on 2026-12-07 in payment-service. The test `a_sweep_that_dies_at_any_of_its_points_leaves_the_payment_to_the_next_sweep_which_debits_once` ended with `the sweep did not die at sweep-before-pick`. The same commit of payment-service had passed on `develop`.

## Cause

The helper `dying_at` of `tests/failpoints.rs` arms a fail point, awaits the work it is given and removes the fail point. `the_sweep_dies_at` and `the_settlement_dies_at` gave it `tokio::spawn(...)` as the work. An argument is evaluated before the function runs, so the task was spawned first and armed second. The tests run on the multi-thread runtime, where a spawned task can start on another worker thread at once. `sweep-before-pick` is the first statement of the sweep, so a sweep that started before the arming passed it and did not die.

## Fix

Both helpers give `dying_at` an `async` block that spawns the task, so nothing runs until `dying_at` has armed the fail point and awaits the block.

The fault was reproduced first: with a wait of 300 ms before the arming, the test failed on its first run with the same message. With the fix the test binary passed six times in a row.

## Why the checks missed it

The window is the time between the spawn and the arming, a few microseconds, and the sweep must reach its first statement inside it. On a host with free cores that almost never happens, so the five runs of the new test and `make verify` passed. A CI runner with two busy cores met it.

## What changed so it is caught next time

A search of every test for a task that is spawned before its fail point is set found only these two helpers. The fail point tests of the durably crates, money-service and remittance-service arm first and spawn second.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
