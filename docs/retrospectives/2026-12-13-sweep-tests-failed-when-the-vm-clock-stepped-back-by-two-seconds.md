# Sweep tests failed when the VM clock stepped back by two seconds

## What happened

On 2026-12-13 a full local run of payment-service failed `a_debit_without_an_answer_leaves_the_session_open_until_the_sweep_finishes_it` in `tests/checkout.rs`: the session stayed `OPEN` after the sweep, [#592](https://github.com/chrysaor/jaypay-rs/issues/592). The run came minutes after colima was started again with less memory.

## Cause

The sweep of the test support moves `requested_at` of every payment one second back and sweeps with a wait of 0, as [the fix of 2026-12-06](2026-12-06-sweep-tests-failed-when-the-vm-clock-stepped-back.md) set it. After the restart the clock of the VM was about two seconds ahead of the host, and its kernel logged `Time jumped backwards` about every ten seconds, several times while the test ran. A step of more than a second between the request and the sweep put the payment in the future for the sweep, which left it.

This is the fifth failure from that clock, after the saga, durably, sweep and pending-account tests. The one second of 2026-12-06 was sized to the steps of about 100 ms seen then.

## Fix

- The sweep of the test support in payment-service and remittance-service moves `requested_at` 30 seconds back. That is far past the steps seen, and short of the 60 seconds of production that some tests sweep with and must not reach. The helper of payment-service is `requests_grow_half_a_minute_older`.
- `clock_steps_back` puts the request two seconds after the clock of the database, the size seen now. `a_payment_requested_before_the_clock_of_the_database_stepped_back_is_paid_by_the_sweep` and `a_debit_requested_before_the_clock_of_the_database_stepped_back_is_completed_by_the_sweep` failed with `REQUESTED` before the change. The files that sweep passed five runs after it.

Production is not changed. Its wait is 60 seconds, so a step of two seconds delays a sweep by at most that much.

## Why the checks missed it

The margin was sized to the steps seen once, and the size of a step depends on how far the VM has drifted, which a restart changes. CI runs on hosted runners without that VM.

## What changed so it is caught next time

The tests of a step back now step by the size seen after a restart, and the margin leaves room for steps fifteen times larger. A test that compares with `now()` of the database and a margin under a few seconds is the pattern to look for: `due_at = now() - interval '1 second'` in `money-service/tests/late_work.rs` and `expires_at` in `payment-service/tests/checkout.rs` still use one second.
