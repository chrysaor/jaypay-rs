# The durably tests hung when the clock of the Docker VM stepped back

## What happened

During a run of the backend tests on the developer machine, `a_message_whose_dispatcher_died_while_sending_it_is_sent_by_another_after_the_lease` in `durably-outbox/tests/outbox.rs` ran for more than 23 minutes and never ended. In the same run, `dispatchers_racing_for_the_same_messages_send_each_once_and_in_order_per_key` failed. The run was stopped, so its failure message was never printed.

## Cause

The tests run PostgreSQL in containers on a colima VM. The lima guest agent sets the clock of that VM to the clock of the host every 10 seconds, and when the machine is busy it sets it back by more than 100 ms: the journal of the VM holds `SyncTime: system time synchronized with host` followed by `Time jumped backwards`.

In the stuck test, the published row had `available_at` 00:09:00.036 and the clock of the VM was set back to 00:08:59.918. The `run_once` of the first dispatcher found no row that was due and returned `None`, so its transport was never called. The row stayed with `attempts = 0` and no lease. The test waited for the transport with `entered.notified().await`, which has no time limit, so it waited forever.

The same assumption runs through most tests of durably-outbox and durably-deadline: a test publishes a message or schedules a deadline with `Duration::ZERO`, and expects the next `run_once`, or a `drain` that stops at the first `None`, to take it. Three tests in money-service `tests/recharge_saga.rs` did the same with the charge, because `send_until_the_charge_is_next` returned before it made the charge due.

Moving `available_at` 300 ms into the future right before the claim, which is what the database sees when its clock steps back 300 ms, reproduced both results: the dispatcher test hung, and the racing test failed with `left: 0, right: 60` on `outcomes.len()`, because every dispatcher stopped at its first `None`. The same move made `a_deadline_whose_worker_died_while_running_it_is_taken_over_after_the_lease` and `a_deadline_whose_last_attempt_died_is_failed_without_running_again` hang, made `scheduling_and_cancelling_commit_and_roll_back_with_the_callers_transaction` fail, and made `a_charge_two_processes_send_at_once_credits_the_wallet_once_and_tells_it_once` time out waiting for the first charge. That the racing test failed in the original run for this reason is likely, since both tests ran at the same time in the same test binary, but it was not confirmed, because its message was lost.

The libraries are right to skip the rows. A row that is due at a time the database clock has not reached is not due, and a running dispatcher or worker polls again and takes it once the clock passes that time.

## Why the checks missed it

[The retrospective of 2026-12-01](2026-12-01-saga-tests-failed-when-the-vm-clock-stepped-back.md) fixed the helpers that set a row due to `now()`, and left the tests that claim a row right after it was written, because they had not failed in repeated runs. They fail only when a step back lands in the few milliseconds between the write and the claim, and the clock steps back by that much only when the machine is busy. Because the waits on `Notify` had no time limit and `cargo test` has none per test, the miss showed as a hang and not as a failure.

## Fix

- The tests of durably-outbox and durably-deadline that expect a claim set the rows they wrote due a minute in the past before the claim, with the `make_available` and `make_due` helpers the files already had. `a_cancelled_deadline_never_runs` does the same, so the `None` it expects comes from the cancel and not from a clock that stepped back.
- `durably-testkit` has `within`, which awaits a future and fails the test after 20 seconds. Every wait on a `Notify` in the tests of durably-outbox, durably-deadline and durably-saga goes through it.
- `send_until_the_charge_is_next` in money-service makes new steps due before it looks at the next step, so the charge is due when it returns.

## What changed so it is caught next time

- A test that expects a claim makes the rows due in the past first, and does not rely on a row written with `now()` being due at the next statement.
- A test that waits for a signal from a handler or a transport waits with `within`, so a missed claim fails after 20 seconds and names what it waited for.
