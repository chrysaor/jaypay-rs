# The sweep tests failed when the clock of the Docker VM stepped back

## What happened

`make verify` failed once on 2026-12-06 in remittance-service. The test `a_refund_that_a_money_service_without_the_refund_endpoint_did_not_take_is_refunded_by_the_sweep_after_the_upgrade` found the remittance `REFUNDING` after two sweeps, where it expected `REFUNDED`. Ten more runs of the same test binary passed.

## Cause

The sweep takes a row whose `requested_at` is before `now()` of the database less the wait of the policy. The tests of remittance-service and payment-service run the sweep with a wait of 0, so a sweep took a row only when the clock of the database had moved forward since the request. The Docker VM (colima) sets its clock to the host every 20 to 30 seconds, by about 100 ms each time, and its journal reports `Time jumped backwards` several times an hour. When that step falls between the request and the sweeps of a test, the row is in the future for both sweeps, they take nothing, and the remittance stays as the request left it.

This is the third failure from that clock, after [the saga tests](2026-12-01-saga-tests-failed-when-the-vm-clock-stepped-back.md) and [the durably tests](2026-12-02-durably-tests-hung-when-the-vm-clock-stepped-back.md).

## Fix

The sweep of the test support moves `requested_at` of every row one second back before it sweeps, so a step of the size the VM makes no longer hides a row. A second keeps a test that sweeps with the wait of production from taking a row it must leave. A test in each service puts the request 500 ms after the clock of the database and expects the sweep to take it. Both failed with the status the request left, `REQUESTED`, before the change.

Production is not changed. Its wait is 60 seconds, so a step of 100 ms delays a sweep by at most that much.

## Why the checks missed it

The failure needs a clock step inside a window of a few milliseconds, so it shows about once in many runs, and the five runs of a new test did not meet it. The two earlier retrospectives fixed the code that compared clocks of the host and of the database. Nobody searched the tests for a comparison inside the database that assumes its clock only moves forward.

## What changed so it is caught next time

The two tests above. A search of the services for `< now()` with a wait that a test sets to 0 found only these two sweeps.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
