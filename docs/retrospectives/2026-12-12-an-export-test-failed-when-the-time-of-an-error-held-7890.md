# An export test failed when the time of an error held 7890

## What happened

`an_export_that_cannot_be_recorded_sends_no_row` in `backend/services/payment-service/tests/exports.rs` failed in CI on PR #562, which changed no payment-service code. The refused export of `/settlement/payouts/export?status=UNCONFIRMED` answered `{"timestamp":"2026-12-12T08:03:21.178905Z","status":500,"error":"Internal Server Error","path":"/settlement/payouts/export"}`.

## Cause

The test checks that a refused export carries none of the member number `1009001`, the staff member `manager-kim`, the last four digits of the bank account `7890` and the byte order mark of a CSV file. It searched the whole body, and the error body holds the time with microseconds. `21.178905` holds `7890`. Nothing leaked. It is the fault of [A banking-service test failed when a random id held the digits of its account number](2026-12-03-banking-test-failed-on-a-random-id-that-held-909.md): a short literal searched in text that holds a value nobody chose.

## Fix

The test reads the error body by its fields. It must have exactly `timestamp`, `status`, `error` and `path`, the status 500 and the path of the export without its query, and no field but the time may hold a value of the export. The new test `a_time_that_holds_the_digits_of_a_value_is_not_a_leak_and_a_value_in_another_field_is` gives the check the body of the failure, which the old search refused, and a body with the member number in `error`, which it must name.

## Why the checks missed it

Four given digits fall in the six digits of the microseconds in about three of every ten thousand errors, and the test reads eight exports. It passed in every run before.

## What changed so it is caught next time

A search of the backend tests for a value that a body must not hold finds the full bank account and the merchant number in `exports.rs`, an account that holds the member number in `remittance-service/tests/invariants.rs`, the account numbers `100-1` and `200-2` in a flow step of `settlement.rs`, and the names of other services in the architecture tests. Each is long or has a hyphen that a time does not have. `100-1` could fall across two groups of a random UUID in the step, about once in twenty thousand UUIDs, and is left as it is.

## What an operator does with a cluster that ran the code

Nothing. Only tests changed.
