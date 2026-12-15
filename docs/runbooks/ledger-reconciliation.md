# Reconciliation of the ledger

money-service keeps every reconciliation of the ledger as a run, see [flow-states.md](../flow-states.md#reconciliation-of-the-ledger) and decision [0163](../decisions/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md). This page says what to do when the runs stop completing or stop being claimed. When a run completes with `MISMATCH`, follow the alert that names the broken number in [alerts.md](../alerts.md).

## Read the runs

- `GET /ledger/reconciliation/runs` on the service port of money-service lists the runs newest first, 50 a page, with `size` and `before`. `GET /ledger/reconciliation/runs/{runId}` shows one with its findings.
- The `outcome` and `failure` of the newest runs say why they did not complete. `instance` names the pod that ran each.

## No run completes, `LedgerNotReconciled`

1. When the newest runs are `TIMED_OUT`, the read takes longer than its 25 seconds. Look for a statement that holds a lock on `ledger_line`, `ledger_entry`, `wallet`, `ledger_hold` or `account_balance` in `pg_stat_activity`, and for a load that slows the database. `jaypay_ledger_reconciliation_duration_seconds` shows how long the reads take.
2. When they are `FAILED`, `failure` holds the error of the database. A failure that names a pool timeout means the 2 connections of `DATABASE_RECONCILIATION_POOL_SIZE` were in use, which an instance cannot reach by itself: look for connections of `application_name` `money-service-reconciliation` that stay open.
3. When they are `ABANDONED`, the instance named in `instance` stopped during the run. Check its restarts and its memory.
4. When there are no new runs at all, follow the next section.

The payouts stay stopped while no run completes, because payment-service reads the reconciliation before it pays. Nothing needs to be lifted by hand for this: the next run that completes with `PASS` is read by the next settlement run.

## Minutes not claimed, `LedgerReconciliationSlotsMissed`

1. Check that at least one money-service runs and that it reaches its database. Each instance logs a `WARN` when it could not run the minute.
2. The worker `reconcile` restarts after a panic, and `jaypay_worker_panics_total{worker="reconcile"}` counts them.
3. A restart of every instance at once leaves a minute or two unclaimed, which stays under the alert.

## Ask for a run

`GET /ledger/reconciliation` reads the ledger at once and keeps the read as a run with `reason` `ON_DEMAND`. It answers 503 `LEDGER_RECONCILIATION_TIMED_OUT` when the read did not end within 8 seconds.
