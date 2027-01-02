# Reconciliation of the ledger

money-service keeps every reconciliation of the ledger as a run, see [flow-states.md](../flow-states.md#reconciliation-of-the-ledger) and decisions [0163](../decisions/archive/0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) and [0164](../decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md). One is scheduled every 30 minutes, and each run that pays the merchants asks for one before it moves money. This page says what to do when the runs stop completing or stop being claimed. When a run completes with `MISMATCH`, follow the alert that names the broken number in [alerts.md](../alerts.md).

## Read the runs

- `GET /ledger/reconciliation/runs` on the service port of money-service lists the runs newest first, 50 a page, with `size` and `before`. `GET /ledger/reconciliation/runs/{runId}` shows one with its findings.
- The `outcome` and `failure` of the newest runs say why they did not complete. `instance` names the pod that ran each.

- `GET /ledger/reconciliation` includes `merchantWriteOffExpense`, the debit balance of `MERCHANT_WRITE_OFF_EXPENSE` summed across merchants. A write-off credits the merchant receivable and debits the expense for the same amount. The expense contributes positively to `difference`, so a balanced write-off leaves that difference unchanged.

## No run completes, `LedgerNotReconciled`

The alert fires 40 minutes after the last completed run, scheduled or asked for. One scheduled run that did not complete is enough when nobody was paid and nobody asked meanwhile. Read why it failed first, then [ask for a run](#ask-for-a-run): when that one completes, the alert ends within two minutes and the schedule goes on by itself.

1. When the newest runs are `TIMED_OUT`, the read takes longer than its 25 seconds. Look for a statement that holds a lock on `ledger_line`, `ledger_entry`, `wallet`, `ledger_hold` or `account_balance` in `pg_stat_activity`, and for a load that slows the database. `jaypay_ledger_reconciliation_duration_seconds` shows how long the reads take.
2. When they are `FAILED`, `failure` holds the error of the database. A failure that names a pool timeout means the 3 connections of `DATABASE_RECONCILIATION_POOL_SIZE` were in use, which an instance cannot reach by itself: look for connections of `application_name` `money-service-reconciliation` that stay open.
3. When they are `ABANDONED`, the instance named in `instance` stopped during the run. Check its restarts and its memory.
4. When there are no new runs at all, follow the next section.

No merchant is paid while no run completes: each run that pays them asks for a reading first and ends as `LEDGER_UNREAD` without one. Nothing needs to be lifted by hand for this. The next run that pays the merchants, within 5 minutes, asks again and pays once its reading completes with `PASS`.

## A run finds a broken invariant, `LedgerInvariantBroken`

Read the newest completed run in `GET /ledger/reconciliation/runs`. Each finding names its `invariant`, its `currency`, how many it counted and a `sample` of up to 50.

1. `JOURNAL_NOT_ZERO`: the lines of the currency add up to `amount` and not to 0. The finding `UNBALANCED_ENTRY` of the same currency names the entries in its `sample`. An entry whose lines of two currencies cancel each other is found in both currencies. Find the flow that wrote the entries and post a correcting entry.
2. `EMPTY_ENTRY`: the entries of `sample` have no line. Find the flow that names the key of each entry to learn what it stands for, and post its lines with a correcting entry when money moved.
3. `UNKNOWN_ACCOUNT_TYPE`: `sample` names the account types the running code does not know, and `ledger_reconciliation_total` of the run holds their sums. They come from a newer release that was rolled back, from an instance of the earlier release that claimed the run while a release that adds a type rolls out, or from a write past the service. During a rollout the finding ends once every instance runs the new release; otherwise roll forward to the release that knows the type, or correct the lines. The settlement stops the payouts on it until a settlement manager lifts the stop.

The run is `MISMATCH` while one of them is found.

## A seal does not agree

Once a business day the scheduled run checks the kept sum of the ledger and writes a row of `ledger_seal`, see [flow-states.md](../flow-states.md#the-kept-sum-of-the-ledger). `agrees = false` stops no payout and fires no alert. The sum is not used again, so each reading reads the whole ledger until a clean one builds the sum again, which money-service does by itself. Find out why it was wrong, because a reading that is asked for decides from the sum.

1. Take the `run_id` of the row and find the `ERROR` "does not pass its seal" of that run in the log. `differs_in` names the parts.
2. `wallets` alone: a wallet was changed without an entry, and the sum is probably right. The next run names the wallets as `WALLET_DIFFERS`. Follow that finding. Each scheduled run writes another such row until the wallets are right.
3. `totals of the day` or `entries of the day`: lines were added to an entry of an earlier day, or a sum was moved wrongly. Lines whose own `posting_xid` differs from the one of their entry show the first. Otherwise keep the log and the rows, and open an issue.
4. `accounts` alone: a row of `ledger_account_sum` was changed by hand or moved wrongly.

## A sum is thrown away

A run with `sums_agree = false` found that the kept sum and the ledger of its snapshot differ, see [flow-states.md](../flow-states.md#the-kept-sum-of-the-ledger). It stops no payout by itself and fires no alert: the whole ledger decided that run, and the readings after it read the whole ledger until a clean one builds a new sum.

1. Find the `ERROR` of that `run_id` in the log. A scheduled run logs "do not give the same reading" with `differs_in`, and a run `ON_DEMAND` logs "is not what the ledger holds" with `differs_in`.
2. A scheduled run with `WALLET_DIFFERS` whose log names `wallets` and `findings` and no other part: the wallets were changed without an entry. Follow the finding, the sum was right.
3. `the ledger of an account` or `the wallets of the sum and their total` of a run `ON_DEMAND`, or any other part of a scheduled run: a row of `ledger_account_sum`, a kept total or a line below the boundary was changed, or a sum was moved wrongly. Compare `ledger_account_sum` of the account with its lines in `ledger_line`. Keep the log and the rows, and open an issue.
4. When the runs `ON_DEMAND` end as `TIMED_OUT` after that, the whole ledger no longer fits in their 8 seconds. Nobody is paid until a scheduled run over a clean journal wrote a new sum, within 30 minutes when that run completes.

Nothing reads the ledger below the boundary for a reading that is asked for, see [limitations.md](../limitations.md#money-service). After a restore, or when a row of the journal may have been changed past the service, wait for the next scheduled run before the merchants are paid: it reads the whole ledger.

## Half hours not claimed, `LedgerReconciliationSlotsMissed`

The alert fires when more than 2 of the 12 half hours of the last 6 hours have no run.

1. Check that at least one money-service runs and that it reaches its database. Each instance logs a `WARN` when it could not run the half hour.
2. The worker `reconcile` restarts after a panic, and `jaypay_worker_panics_total{worker="reconcile"}` counts them.
3. A restart of every instance at once leaves no half hour unclaimed, because an instance claims the one it starts in. An environment that was off for more than an hour and a half is over the alert, which then stays until those half hours are more than 6 hours old. Nothing is read again for them: one run reads the whole ledger.

## Ask for a run

A run that pays the merchants asks for one itself [before it moves money](../flow-states.md#the-reading-before-the-money-moves), so runs with `reason` `ON_DEMAND` that nobody asked for are its readings.

`GET /ledger/reconciliation?freshness=strict` reads the ledger after you asked and keeps the read as a run with `reason` `ON_DEMAND`. It reads the kept sum and what came in since when a sum serves, so it does not see a row below the boundary that was changed past the service. Use it after you corrected something: the alerts of the ledger follow the newest completed run, so without it they keep the numbers of before the correction until the next half hour or the next payout. Without `?freshness=strict` the answer is the newest run of any instance when it passed and ended in the last 60 seconds, or the run that is being read now when it passes, and else a new read, so a mismatch is always read again. `runId` and `readAt` say which run answered and when it read. Either way it answers 503 `LEDGER_RECONCILIATION_TIMED_OUT` when the read did not end in time, 8 seconds for a read that was asked for. Ask again: a run past its deadline is not waited for any more, and the next request marks it `ABANDONED`. Reads asked of one instance start at least 5 seconds apart, so a 429 `RECONCILIATION_BUSY` says to ask again after the seconds of `Retry-After`. `jaypay_ledger_reconciliation_asked_total{answer="busy"}` counts those answers, and many of them mean that callers ask more often than the reads can start.

The `scope` of a completed run says what its differences stop. `MERCHANT_ONLY` names in `merchantDifferences` each merchant whose payables differ, and `GLOBAL` means something else differs or more than 100 rows of merchants did, with `merchantOverflow` true. payment-service still stops every payout on a `MISMATCH` of either scope.
