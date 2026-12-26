# The reconciliation of the bank statements stayed stopped after a panic

## What happened

A panic in the loop that reconciles the statements of the bank ended that loop in its instance of banking-service, and only a restart of the process started it again. No panic is known to have happened. Reading the code for [#1038](https://github.com/chrysaor/jaypay-rs/issues/1038) found it.

## Cause

`app` of banking-service started the loop with `tokio::spawn` alone. The other rounds of the services start through `Workers`, which starts a round again and counts its panics. The list of tasks that end for good in [limitations.md](../limitations.md) did not name this one.

## Fix

The loop starts through `Workers` as `reconcile-bank-statements`, so it starts again after `RESTART_AFTER` and `jaypay_worker_panics_total` counts the panic.

## Why the checks missed it

The tests called one reconciliation at a time, and none ran the loop. `BankStatementNotReconciled` would have fired after 6 hours and named a missing statement, not a stopped loop.

## Prevention

The [test of the loop](../../backend/services/banking-service/tests/statements/restart.rs) lets the first statement of the bank panic and expects the day to be reconciled and one panic to be counted.
