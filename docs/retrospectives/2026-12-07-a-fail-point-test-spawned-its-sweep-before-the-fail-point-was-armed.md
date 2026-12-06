# A fail point test spawned its sweep before the fail point was armed

## What happened

The CI of a pull request that changes remittance-service only failed on 2026-12-07 in payment-service. The test `a_sweep_that_dies_at_any_of_its_points_leaves_the_payment_to_the_next_sweep_which_debits_once` ended with `the sweep did not die at sweep-before-pick`. The same commit of payment-service had passed on `develop`.

## Cause

The helper `dying_at` of `tests/failpoints.rs` arms a fail point, awaits the work it is given and removes the fail point. `the_sweep_dies_at` and `the_settlement_dies_at` gave it `tokio::spawn(...)` as the work. An argument is evaluated before the function runs, so the task was spawned first and armed second. The tests run on the multi-thread runtime, where a spawned task can start on another worker thread at once. `sweep-before-pick` is the first statement of the sweep, so a sweep that started before the arming passed it and did not die.

## Fix

Both helpers give `dying_at` an `async` block that spawns the task, so nothing runs until `dying_at` has armed the fail point and awaits the block.

The fault was reproduced first: with a wait of 300 ms before the arming, the test failed on its first run with the same message. With the fix the test binary passed six times in a row.

## A second cause in the same helper

A run on the Docker VM failed at other points of the same test, `the sweep did not die at payment-after-debit`, about once in fifteen runs. `the_sweep_dies_at` called the sweep of the service itself, not the sweep of the test support that first moves `requested_at` one second back, see [the sweep tests and the clock of the VM](2026-12-06-sweep-tests-failed-when-the-vm-clock-stepped-back.md). When the clock of the VM stepped back, the dying sweep took no payment and never reached a fail point after the pick.

It was reproduced by putting the request 500 ms after the clock of the database before the dying sweep: the test failed at `sweep-after-pick` with 0 sweeps counted where it expects 1. The helper now moves the requests a second back first, and the test keeps the step of the clock, so it fails again if the helper loses that line. Six runs in a row passed.

## Why the checks missed it

The window is the time between the spawn and the arming, a few microseconds, and the sweep must reach its first statement inside it. On a host with free cores that almost never happens, so the five runs of the new test and `make verify` passed. A CI runner with two busy cores met it.

## What changed so it is caught next time

A search of every test for a task that is spawned before its fail point is set found only these two helpers. The fail point tests of the durably crates, money-service and remittance-service arm first and spawn second.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
