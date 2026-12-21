# A payment of a merchant with a bank account was not settled for eight minutes

## What happened

On 2026-12-12 `make smoke` ran five times on a local stack whose volumes held weeks of data, about 71,000 payments of load runs among them, [#547](https://github.com/chrysaor/jaypay-rs/issues/547). Run 3 failed with `the settlement job never settled payment <id> after 90s`. That payment and one that run 2 left, both of a merchant with a bank account, stayed `PAID` for about eight minutes while a run of settlement started every 30 seconds. Both were settled in the same second in the first run after the stack was started again, a run that took 72 seconds. Run 5 failed with `PostgreSQL uses 81% of its memory limit`. The stack was taken down right after, so the logs of the services were gone, and Prometheus keeps three days. CI starts on empty volumes and showed neither failure. No user reported it.

## Cause

Which path held the two payments that day cannot be read any more. Reading `settle_paid_payments` found every path that leaves a payment of a merchant with an account `PAID` through every run, and `tests/settlement.rs` now brings each of them about:

- banking-service answers an error about the account. `registered_account` read any answer that was not a success as no account, so a 500 or a 503 of banking-service, whose database failed or gave no connection in time, held the payment as `NO_BANK_ACCOUNT` and logged `Merchant <id> has no bank account`. The test of that case asserted this. It failed for 500, 502, 503, 401, 403 and 429 after the change of the test, and passes after the fix.
- banking-service does not answer about the account of a merchant whose payments come first. The run read the payments in the order of their number and ended at the first lookup that was not answered. On that stack about 300 payments of a merchant without an account came first in every run, so one lookup of that merchant that timed out after the 10 seconds of the HTTP client kept every other merchant from being paid. The test puts 30 payments of a merchant without an account, a merchant whose lookup is not JSON and one answered 503 before a merchant with an account. It failed before the fix, because the run ended at the second merchant.
- Another run holds the lock of the payouts of a merchant. The start of a payout waited for that lock for at most `lock_timeout`, one second, and then the store failed, which ended the run for every payment after it, while `settle_once` logged nothing about the end of the run. The test holds the lock in another transaction. It failed before the fix with an error of the run.
- money-service does not answer the reconciliation of the ledger, or the ledger of each merchant, within the 10 seconds of the HTTP client. The run pays nothing and logs a warning, by design, and `a_run_that_cannot_read_the_reconciliation_sends_no_payout_and_the_next_run_that_reads_it_pays_without_a_lift` already covered it. On 2026-12-12 both reads summed the whole ledger on each call, and a read of the ledger of each merchant had taken 11.3 seconds two days before, [The read of the ledger of each merchant took eleven seconds](2026-12-10-the-read-of-the-ledger-of-each-merchant-took-eleven-seconds.md). A PostgreSQL at the edge of its limit makes such a read slower.

What was ruled out: a payout whose attempt the bank keeps processing is asked about and holds back no other payment, which the new test `a_payout_whose_attempt_is_open_does_not_keep_the_payments_after_it_from_being_paid` shows. The 300 payments without an account cost one lookup a run, not one each. Two runs of one instance never overlap, because the worker waits 30 seconds after a run ends. No payout stop was in force, so the stop of a ledger that does not reconcile was not the cause either.

The 72 seconds are the sum of the calls of one run, each below its timeout: the reconciliation of the ledger, a read of the ledger for each page of merchants, a lookup for each merchant and a record, a transfer and a confirmation for each payout, on a PostgreSQL whose cache was cold after the start. This is read from the code, not measured.

The memory check counted the cache of the files PostgreSQL read, which a volume with weeks of data fills and the kernel takes back, decision [0167](../decisions/archive/0.20.0/0167-the-memory-check-of-postgresql-in-the-smoke-leaves-out-the-cache-of-its-files.md).

## Fix

Only 404 is no account. Any other answer and no answer leave the payments of that merchant `PAID` and unheld for the next run, the run logs a warning that names the merchant and goes on with the next merchant. The start of a payout takes the lock of the merchant with `pg_try_advisory_xact_lock` and leaves the payment to the next run when another run holds it, decision [0166](../decisions/archive/0.20.0/0166-a-settlement-run-skips-a-merchant-whose-account-is-not-answered-and-goes-on.md). Each run is counted in `jaypay_settlement_runs_total` by how it ended, and a run the store ended logs an `ERROR`. `make smoke` writes the logs of every container to `build/stack-logs/smoke-<UTC time>` when it fails, before anything can take the stack down.

## Why the checks missed it

The tests of the run had one merchant with an error of banking-service, and asserted the wrong reading of it, and no test put a merchant whose lookup fails before another. No test held the lock of a merchant. CI runs the smoke on empty volumes, where the reads of the ledger are fast and the cache of PostgreSQL is small, and keeps the logs of a failed smoke, which a local `make smoke` did not.

## What changed so it is caught next time

The five tests above. The counter of the runs says in Prometheus why runs paid nothing after the logs are gone, and a failed local smoke keeps the logs. A lookup that reads an answer of another service as a fact, such as no account, reads only the answer that says so and treats every other as no answer.

## What an operator does with a cluster that ran the code

A payment held as `NO_BANK_ACCOUNT` whose merchant has a registered account is paid by the first run that reads the account, and the record of its payout clears the hold. The log lines `Merchant <id> has no bank account` of a merchant with an account were errors of banking-service. Nothing else needs to be repaired.
