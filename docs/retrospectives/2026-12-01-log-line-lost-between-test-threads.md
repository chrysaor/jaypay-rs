# A test lost the log line it asserted on

## What happened

The `backend` check of [#45](https://github.com/chrysaor/jaypay-rs/pull/45) failed in `a_ledger_that_does_not_reconcile_pays_nothing_and_stops_the_payouts` of payment-service. The test expected one ERROR line and found none. Every assertion before it passed: nothing was paid out, nothing was recorded in the ledger and the payment stayed paid. The same tests had passed six times in a row and once more in `make verify` on the machine they were written on. The merge command waits for the checks, so the PR stayed open.

## Cause

The tests collected the log with `tracing::subscriber::set_default`, which sets a subscriber for one thread. tracing decides once for the whole process whether a log statement has a listener, and when one subscriber exists it asks only the thread that reaches the statement first. When a test thread without a subscriber reached the ERROR statement first while another thread held the subscriber, the statement was marked as having no listener, and the thread with the subscriber then wrote nothing.

A test of ten lines that takes exactly this path, a thread without a subscriber and then the thread with one through the same statement, failed on every run with zero lines where one was expected.

## Why the checks missed it

The order of the test threads decides it, and the order that loses the line did not come up in seven local runs. Repeating a new test five times catches a failure that comes up often, not one that needs a certain order on a machine with fewer cores. remittance-service collected a log line the same way in one test since [#13](https://github.com/chrysaor/jaypay-rs/pull/13), and it passed every run so far.

## Fix

[#45](https://github.com/chrysaor/jaypay-rs/pull/45) sets one subscriber for the whole process in the tests of payment-service and remittance-service, and the subscriber writes to the output that the thread of the test holds. A log statement then always has a listener, whichever thread reaches it first.

## What changed so it is caught next time

- `logged_holds_a_line_that_a_thread_without_a_capture_reached_first` in payment-service takes the path that lost the line. It fails with a subscriber for each thread and passes with one for the process.
- No test in `backend/` calls `tracing::subscriber::set_default` any more. A test of a later service that asserts on a log line takes the capture of these tests.
