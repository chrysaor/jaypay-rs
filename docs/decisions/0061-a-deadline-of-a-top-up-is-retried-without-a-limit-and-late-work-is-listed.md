# 0061. A deadline of a top-up is retried without a limit, and late work is listed

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

money-service gives its deadline worker `max_attempts: u32::MAX`, so a deadline of a top-up never becomes failed. `docs/flow-states.md` and `docs/message-guarantees.md` described a failed deadline, one that used its attempts and never runs again, as a state of a top-up, with the alert `DeadlineFailed`. [#272](https://github.com/chrysaor/jaypay-rs/issues/272) asked which of the two was meant. [#262](https://github.com/chrysaor/jaypay-rs/issues/262), gap 1 of `docs/flow-states.md`, asked for a list of the failed deadlines and of the outbox messages that wait, for an action that runs a failed deadline again, and that a top-up whose deadline failed ends or reaches the review list.

What the decisions and the source say:

- Decision [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md), released with 0.10.0, says that a deadline that fails runs again after 1 second, doubling up to 30 seconds, without a limit, and that no sweep is left. The setting came with the commit of that decision, and its longest delay is the constant `SWEEP_EVERY`, the 30 seconds of the sweep of the Java version that it replaces.
- The handler of a deadline writes only through the transaction it receives, which rolls back with every run that fails, so a run that is repeated changes nothing twice.
- `durably_deadline::overdue` measured the time since `due_at`, and each retry moves `due_at` into the future. A deadline that failed every 30 seconds was therefore never due for 5 minutes, and `DeadlineOverdue` did not fire for it. Only a `WARN` for each attempt showed it.

## Options

Whether a deadline of a top-up may fail:

- A number of attempts. After them the deadline is marked failed, the top-up stays running, and a person runs the deadline again with a reason that is recorded, as decisions [0050](0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) and [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) say.
- No limit, as it is. The documents say so, and an alert and a list show a deadline that keeps failing.

## Decision

- A deadline of a top-up is retried without a limit. The setting stays, because decision 0012 chose it, and the documents now say that no deadline of a top-up becomes failed. A test of money-service fails a deadline more often than the default of a worker allows and checks that it is still tried.
- `durably_deadline` keeps the time a deadline was first due in the new column `first_due_at`, and `overdue` counts from it, so `DeadlineOverdue` fires 5 minutes after that time for a deadline that keeps failing as for one that no worker ran. `durably_outbox` already does the same with `published_at`.
- `GET /money/late-work` lists the deadlines first due and the messages published more than a minute ago, the oldest first and at most 100 of each, with the top-up, the kind, the attempts, the last error and the time since when. The Reviews page of the admin console shows both lists to every staff role.
- No action runs a deadline again or cancels a message. Both are tried again by themselves, at most 30 and 60 seconds apart, so an action would do what the worker does anyway and would leave an audit row for a change that changed nothing.
- `DeadlineFailed` and `jaypay_deadlines_failed` stay. They are silent with this setting and fire when a row is marked failed all the same, and the list marks such a row.

## What we gave up

- A top-up whose deadline keeps failing stays running until the cause is removed. A person sees it, with the error, and cannot end it.
- A message that can never be sent stays in the outbox and holds back the later messages of its key. A person sees it and cannot cancel it.
- A deadline that fails for good is run every 30 seconds for as long as it exists.
- The list shows the 100 oldest of each. `jaypay_outbox_messages` says how many messages there are, and nothing counts the late deadlines.

## When to decide again

- When a deadline of a top-up is found that can never succeed: a number of attempts, and with it the action that runs a failed deadline again and a way to end the top-up by hand.
- When a message is found that can never be sent: an action that cancels it, with a reason, and what happens to the top-up it belongs to.

## Links

- [#262](https://github.com/chrysaor/jaypay-rs/issues/262)
- [#272](https://github.com/chrysaor/jaypay-rs/issues/272)
- [0012](0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md)
- [0059](0059-a-worker-outlives-a-panic-and-counts-it.md)
