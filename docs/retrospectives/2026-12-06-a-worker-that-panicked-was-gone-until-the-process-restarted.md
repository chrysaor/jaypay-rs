# A worker that panicked was gone until the process restarted

## What happened

[#271](https://github.com/chrysaor/jaypay-rs/issues/271) reports from the source that a durably worker of money-service that panics is not started again and that nothing shows it. The issue records no occurrence on a running stack. The test written for it showed it: a transport that panicked once ended its dispatcher, and the message of another key was still unsent 20 seconds later.

## Cause

`durably_core::run_until` awaited each step without catching a panic, so a panic of `Transport::send` or `DeadlineHandler::handle` unwound through `Dispatcher::run` or `DeadlineWorker::run` and ended the task. `app` in `backend/services/money-service/src/lib.rs` started each worker with `tokio::spawn` and dropped the `JoinHandle`, so nothing read how the task ended. The row the worker had taken kept its lease for 60 seconds. An instance has one deadline worker, so after one such panic it ran no deadline until it restarted. The three periodic rounds in the same function were spawned the same way.

## Fix

`Dispatcher::run` and `DeadlineWorker::run` catch the panic, count it and retry the row like one that failed, and money-service starts a worker again when it ends and serves `jaypay_worker_panics_total` with the alert `WorkerPanicked`, decision [0059](../decisions/archive/0051-0100/0059-a-worker-outlives-a-panic-and-counts-it.md). Before the change the two new tests failed with `timed out waiting for the dispatcher to send the other key` and `timed out waiting for the worker to run the next deadline`.

## Why the checks missed it

No test let a transport or a handler panic inside `run`. `backend/libs/durably/LIMITS.md` said so in its list of what no test covers, and said under the worker loop that `run` does not catch a panic and that the task has to be watched. The fault tests panic inside `run_once`, where the panic is meant to reach the test as the death of a process. The tests of money-service build the dispatchers and the deadline worker with `recharge_steps`, `wallet_recharges` and `recharge_deadlines` and drive them step by step, and none calls `app`, the function that spawned the workers and dropped their handles. No metric or alert existed for a worker, so no rule test could fail either.

## What changed so it is caught next time

- `durably-outbox/tests/outbox.rs` and `durably-deadline/tests/deadline.rs` panic a transport and a handler once inside `run` and check that the row is retried with its lease given back and that the other key and the next deadline are handled.
- `durably-outbox/tests/failpoints.rs` panics a running dispatcher outside its transport and checks that it goes on and that the message waits for its lease.
- `backend/services/money-service/tests/workers.rs` panics and ends a worker under `keep_running` and reads the count from the metrics text.
- `alerts.test.yml` checks `WorkerPanicked`.
- Not done: no test starts `app` and panics one of its workers, so the wiring of the nine workers to `keep_running` is read and not tested. The periodic tasks of payment-service, remittance-service, money-query-service and event-flow-service, and `send_in_order` and `read_every_partition` in `backend/libs/common`, are spawned with a dropped handle and still end with a panic.

## What an operator does with a cluster that ran the code

Nothing in the data. A row whose worker had panicked kept its lease for 60 seconds and was then taken by a worker that still ran. A process that has run for long on the old code may have lost workers without a trace, and a restart brings them back.
