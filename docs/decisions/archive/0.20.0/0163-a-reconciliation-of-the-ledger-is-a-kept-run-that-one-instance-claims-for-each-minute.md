# 0163. A reconciliation of the ledger is a kept run that one instance claims for each minute

## Release

0.20.0

## Status

accepted

## Context

money-service reconciles the ledger in one `REPEATABLE READ` snapshot, decision [0058](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0058-ledger-reconciled-on-a-schedule-for-its-alerts.md). [#686](https://github.com/chrysaor/jaypay-rs/issues/686) names what is missing: its result lives only in gauges and logs, so what was checked, on which snapshot and with which result cannot be shown later. Every instance runs it every minute, nothing makes one run for each minute, and no deadline covers the whole run. The issue comes from step 1 of the external review of continuous ledger assurance of 2026-12-15, which asks for a run kept apart from its result, where missing or stale evidence never gives `PASS`, a crashed attempt stays visible, one run for each scheduled slot over every instance, a whole-run budget besides `statement_timeout`, a pool that keeps capacity for the requests, and a settlement gate that stays closed on a failed, missing or stale reconciliation.

On 2026-12-15 the owner decided fourteen points on the design of the issue. This record holds the ones that the first pull request builds. The settlement gate, the invariants for each currency and the measurements are pull requests 2 to 4 of #686.

## Options

For one run of each minute over every instance, the design named three ways:

- **A unique slot with fencing on the state of the run.** Each instance inserts the run of the minute, a unique index lets one insert win, and the run is completed only by a conditional update while it is still `RUNNING` and before its deadline.
- **A lease** that an instance takes and renews.
- **An advisory lock alone**, which leaves no row behind.

## Decision

A unique slot with fencing, as the owner decided.

- **The run.** `ledger_reconciliation_run` keeps each run with its reason, `SCHEDULED` or `ON_DEMAND`, its outcome, `RUNNING`, `COMPLETED`, `FAILED`, `TIMED_OUT` or `ABANDONED`, and apart from it its control result, `PASS`, `MISMATCH`, `INCOMPLETE` or `NOT_APPLICABLE`. Check constraints keep every outcome but `COMPLETED` at `INCOMPLETE`, so a run that did not end never passes. A completed run keeps when it read, `snapshot_xmin`, the counts, its findings by run, invariant and currency with a sample of 50, and the totals of each account type and currency.
- **The result.** `MISMATCH` when the read finds the difference, an unbalanced entry or a wallet that differs, the three numbers the settlement gate checks today. The other invariants are kept as findings and watched. `NOT_APPLICABLE`, a ledger without lines, gates like `PASS`.
- **One run for each minute.** A scheduled run is claimed by `INSERT ... ON CONFLICT DO NOTHING` on the unique `slot`, the start of its minute. The run completes only through an update that requires `RUNNING` and a deadline not yet past, made last in its transaction right after what is left before the deadline is set again as the timeout of each statement and of the idle time, so a commit lands at most that last update past the deadline, so a read that ends late is kept as `TIMED_OUT` and one that ends after the sweep is not kept.
- **A crash.** The next instance that reconciles marks every run 5 seconds past its deadline `ABANDONED`. A minute that no instance claimed is counted in a gauge, not written as a row.
- **The budget.** A scheduled run has 25 seconds and an asked-for run 8. Each statement gets what is left as its `statement_timeout`, with a timeout of the client on top, and no `transaction_timeout`, as the owner decided.
- **The pool.** The read runs on a pool of its own of 2 connections, so it never takes a connection from the requests.
- **Asked-for runs.** `GET /ledger/reconciliation` keeps each read as a run, the evidence of what a payout relied on. Requests that arrive while an instance reads share that read, and none gets the result of a read that ended before it arrived. A read that does not complete answers 503 or 500 without numbers, so a caller of an earlier release never takes zeros for a ledger that reconciles.
- **The gauges.** Every instance serves the completed run with the newest read that the database keeps, not the one with the highest id, since a run claimed first can read last, so an instance that did not run serves the same numbers.
- **Runs are kept.** A rule of retention is a separate issue after measurement.
- **The interval stays 60 seconds** until the measurements of #686 decide.

## What we gave up

- A minute that no instance claimed has no row, only a count of the last hour.
- Runs are kept without a limit until the issue of retention decides one.
- An instance reads only its own requests together. Requests to two instances read twice.
- Findings are not split by currency yet: `currency` is empty until pull request 2.
- Asked-for runs have no rate limit yet beyond sharing one read: each request that does not join a read keeps a run. The limit comes with the settlement gate in pull request 3.

## When to decide again

- When an audit needs a row for each missed minute: a sweep that writes them.
- When the measurements of #686 show the read too slow for 60 seconds or the budget.
- When the runs grow past what a table without retention should hold.

## Links

- [#686](https://github.com/chrysaor/jaypay-rs/issues/686)
- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- [#488](https://github.com/chrysaor/jaypay-rs/issues/488)
- Decision [0138](../0.19.0/0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md)
