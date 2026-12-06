# 0059. A worker outlives a panic and counts it

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`durably_core::run_until`, the loop behind `Dispatcher::run` and `DeadlineWorker::run`, did not catch a panic, and money-service started each worker with `tokio::spawn` and dropped the handle. One panic of a transport or a handler ended that worker until the process restarted, and nothing said that a worker was gone: no metric, no alert, and no log line beyond the message of the panic itself. An instance has one deadline worker, so that instance ran no deadline again, and a top-up that waited for its timeout stayed running until another instance took the deadline. No test let a transport or a handler panic inside `run`. [#271](https://github.com/chrysaor/jaypay-rs/issues/271) asked for one of two answers and for the choice to be recorded.

The workspace sets no `panic` in a profile of `backend/Cargo.toml`, so a panic unwinds and can be caught.

## Options

- Catch the panic of a step, count and log it, treat the step as failed and go on.
- End the process on a panic and let Kubernetes start it again.

What each does, read from the code:

| | Catch and go on | End the process |
| --- | --- | --- |
| The lease of the row | Given back at once when the transport or the handler panicked, by the same write that stores a retry. Kept until it ends when the panic was elsewhere in the step | Kept until it ends, 60 seconds, for every row the process had taken |
| The open transaction of a deadline handler | Rolled back by the worker, as after an error | Rolled back by PostgreSQL when the connection closes |
| Advisory locks | The crates take only `pg_advisory_xact_lock`, which goes with the transaction | The same |
| A message that panics every time | It blocks its key, with a growing delay, `attempts` and `last_error` in its row. The other keys and the deadlines go on | Every instance that takes it ends. The outbox has no limit on attempts, so the instances restart in a loop and stop serving requests, sagas and deadlines with them |
| A deadline that panics every time | It is retried with a growing delay and marked failed after `max_attempts`, and the next deadline runs meanwhile | Each attempt ends an instance and waits for the lease. It is marked failed after `max_attempts`, which money-service sets to 10, decision [0061](0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md) |
| What the panic left in memory | Stays: a poisoned lock or a half-changed value of the transport or the handler is used again | Gone with the process |

## Decision

- A worker catches the panic and goes on. The owner's two principles decide it: one failure must not stop the rest, the direction set for the sweep in #255, and no state may be left that nobody can trace. Ending the process turns one message that always panics into a restart loop of every instance, while catching it keeps the failure to one key or one deadline and writes it into the row.
- `durably-core` has `Panics`, a count that every clone shares, and `Panics::caught`, which polls a future inside `std::panic::catch_unwind` and returns a panic as the error `Panicked`, counted and logged as an `ERROR`. No dependency was added for it.
- `Dispatcher::run` and `DeadlineWorker::run` wrap `Transport::send` and `DeadlineHandler::handle` in it, so a panic takes the path of an error: the lease is given back, the attempt counts, the delay grows, and `last_error` says `panicked: ` with the message. `run_until` wraps the whole step as well, for a panic outside the transport or the handler: the loop waits the poll interval and calls the step again, and the row keeps its lease.
- `run_once` catches nothing. The fault tests set a fail point to `panic` to stand for a process that dies, and they need that panic to reach the test.
- The crates have no metric of their own, so a worker hands out its `Panics` and the service serves it. money-service serves `jaypay_worker_panics_total` by `worker`, and `WorkerPanicked` fires for 10 minutes after a panic.
- money-service runs each of its nine background workers, the three periodic rounds among them, under `keep_running`, which starts a worker again 5 seconds after it panicked or returned and logs an `ERROR` with its name. That covers a panic the crates do not catch and the rounds that do not go through them.

## What we gave up

- The process keeps running with whatever the panic left in memory. A transport or a handler whose own lock is poisoned fails or panics on every later call, which the count and the alert show, and only a restart clears.
- The count lives in the process and starts at 0 with it. A panic just before a restart is in the log and not in the metric.
- A worker that returns without a panic is started again and logged, and is not counted, because the metric counts panics.
- A build with `panic = "abort"` catches nothing and behaves like the option that was not chosen.
- `run_until` takes one more argument, a change for a caller outside this repository.
- Only money-service was changed. The periodic tasks of payment-service, remittance-service, money-query-service and event-flow-service and two tasks of `backend/libs/common` still end with a panic. This change does not touch them.

## When to decide again

- When a panic leaves a worker broken in memory often enough that a restart is the better answer, which the alert would show as one that does not stop.
- When the services are built with `panic = "abort"`.

## Links

- [#271](https://github.com/chrysaor/jaypay-rs/issues/271)
- [#255](https://github.com/chrysaor/jaypay-rs/issues/255)
- [#212](https://github.com/chrysaor/jaypay-rs/issues/212)
