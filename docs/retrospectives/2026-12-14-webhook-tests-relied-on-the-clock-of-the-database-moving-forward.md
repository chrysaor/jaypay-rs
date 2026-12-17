# The webhook tests of payment-service relied on the clock of the database moving forward

## What happened

On 2026-12-14 a local run of the whole suite of payment-service failed in `a_refund_its_event_and_the_statement_name_the_order_of_the_payment` of `tests/order_ids.rs`: `webhook_event` held no row where four were expected. Eight runs of the test alone passed.

## Cause

A refund writes its webhook events to `outlast_outbox`, whose `available_at` defaults to `now()` of the database, and `Dispatcher::run_once` takes a row when `available_at <= now()`. The test drained the outbox right after the refunds. When the clock of the Docker VM steps back between the two, every row is in the future and the drain takes nothing. The dispatcher sends only the first row of a key, so no event of the merchant reached `webhook_event`.

money-service moves the outbox rows that were not tried yet a minute back before each step since [the retrospective of 2026-12-01](2026-12-01-saga-tests-failed-when-the-vm-clock-stepped-back.md). The review of every comparison with `now()` on 2026-12-12, in [Four more tests relied on the clock of the database moving forward](2026-12-12-four-more-tests-relied-on-the-clock-of-the-database-moving-forward.md), read the comparisons in the code of the services and the shared library, and the one of the outbox is in outlast, so the drains of payment-service in `tests/webhooks.rs` and `tests/order_ids.rs` kept the old pattern.

## Fix

`Payment::dispatch_webhooks` of the test support moves the rows that were not tried yet a minute back before each step, as money-service does, and both test files drain through it. A new test, `the_dispatch_of_these_tests_takes_an_event_written_after_the_clock_of_the_database`, puts the rows two seconds after the clock of the database and failed with no event before the change. Both files passed five runs after it.

## Why the checks missed it

A failure needs a clock step inside a window of a few milliseconds, and GitHub's runners do not step their clock. The review of 2026-12-12 searched the services and the shared library, not the queries of outlast that the tests call.

## What changed so it is caught next time

The new test. A test that drains an outbox of outlast does it through a helper that moves the rows back first: `settle` of money-service and `dispatch_webhooks` of payment-service.

## What an operator does with a cluster that ran the code

Nothing. Only the tests changed.
