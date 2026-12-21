# 0171. A reconciliation of the ledger names the scope of what differs

## Release

0.21.0

## Status

accepted

## Context

Decision [0164](../0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md) made `ACCOUNT_BALANCE_DIFFERS` gate, so a balance row of one merchant that differs stops every payout until pull request 3 of [#686](https://github.com/chrysaor/jaypay-rs/issues/686) stops only the payouts of that merchant. The review of the settlement gate of that pull request asked for complete evidence of the scope before any stop is narrowed: a run must say whether only merchants differ and name every one of them, a read that lifts a stop must not use a snapshot taken before the stop, and the reads asked for must be bounded.

On 2026-12-17 the owner accepted four decisions on that review. D6 splits the work into three pull requests, each safe when merged without the next: A, the evidence and the admission of the reads in money-service, B, the guarded lift and its rollout fence in payment-service, and C, the stops of one merchant and the pending obligations. D8 sets the limits of a read asked for: a deadline of 15 seconds for the caller, at most 8 seconds for each read, reads of one instance that start at least 5 seconds apart, and at most 64 callers waiting. This record holds what pull request A builds.

## Options

For a run with more merchants that differ than it keeps:

- **The scope is global.** The run keeps the first 100 rows and says it overflowed.
- **Every row is kept.** The run names every merchant however many differ.

For a read asked for that has to be fresh:

- **A strict read.** It joins only a read that has not started when it arrives.
- **A time to compare.** The caller compares `readAt` with the time of its stop.

## Decision

The scope is global past 100 rows, because the review asks for bounded evidence and a run that cannot name every merchant cannot narrow a stop. A strict read, because the review and D8 ask that a lift never uses an older snapshot, and a caller that compares times still waits for a read that may not come.

- **The scope.** A completed run of `algorithm_version` 3 keeps `scope`, `CLEAN`, `MERCHANT_ONLY` or `GLOBAL`. It is `MERCHANT_ONLY` only when every finding that gates is an `ACCOUNT_BALANCE_DIFFERS` of the payables of merchants, the run counted no other balance row that differs, the rows it counted add up to the rows it kept, and each owner is a merchant number. Anything else that differs is `GLOBAL`, which wins.
- **The evidence.** The rows of merchants that differ are read in the same `REPEATABLE READ` transaction as the rest of the run and kept in `ledger_reconciliation_merchant_difference`, at most 100, by currency and then merchant, with `booked`, the balance of the lines, `reserved` and the open holds, in the transaction that completes the run. `merchant_overflow` and `merchant_differences` say whether more differed and how many.
- **The checks.** Money migration `0046` adds the columns as nullable, because a money-service of 0.20.0 still completes runs of algorithm 2 during a rollout, and checks that a run that is not completed has no scope, that a completed run of algorithm 3 has one, that `CLEAN` goes with `PASS` and `NOT_APPLICABLE` only, and that an overflow is `GLOBAL`. The checks are added `NOT VALID`, and `0047` validates the runs already kept in a transaction of its own, as `0041` and `0042` did, so the scan of the kept runs does not hold the exclusive lock of the `ALTER TABLE` while instances of the earlier release reconcile.
- **The answer.** `GET /ledger/reconciliation` answers `contract` 2, `freshness` and the scope of its run, and `GET /ledger/reconciliation/runs` the scope of each run of algorithm 3, see [api-contract.md](../../../api-contract.md#get-ledgerreconciliation).
- **Fresh reads.** `?freshness=strict` waits for a read that starts after the request arrived. A request without it shares a read that is running, as decision [0163](../0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) made it.
- **Limits.** The header `x-jaypay-deadline-ms` carries the deadline of the caller, and money-service waits at most 15 seconds and that, less a second for the answer. Reads of one instance start at least 5 seconds apart, but a request of a service named in `X-JayPay-Service` with neither `freshness` nor the header, which payment-service of 0.20.0 sends with a timeout of 10 seconds, starts a read at once as before, so the settlement does not lose its read while it is not yet changed. Every caller that waits or shares a read counts towards the 64, and the callers that name no service, such as a viewer of the admin console, take at most 32 of them, so a viewer cannot leave payment-service without a read. A request past them, one that would share a read that cannot end before its deadline, and a strict read whose spacing leaves no time for a read answer 429 `RECONCILIATION_BUSY` with `Retry-After` at once. A strict read that waits for a running read assumes it ends soon, as most do, and answers the same 429 when its deadline passes before its own read could start in time. A caller that leaves frees its place, and a read nobody waits for any more does not start. The read itself keeps its 8 seconds.
- **The gate.** payment-service still stops every payout on a `MISMATCH`. Nothing is narrowed until pull request C.

## What we gave up

- A run with more than 100 rows of merchants stops every payout, even when only merchants differ.
- The limits hold for one instance. Two instances can start reads within 5 seconds of each other, and the measurements of #686 say what that costs.
- A strict read can wait for the read that is running to end and then for a whole read of its own, so it is refused when its deadline is too close.
- A run of algorithm 2 has no scope, and a consumer reads it as `GLOBAL`.

## When to decide again

- When pull request C stops the payouts of one merchant: whether 100 rows are enough.
- When the measurements of #686 show the load of reads asked for across instances.

## Links

- [#686](https://github.com/chrysaor/jaypay-rs/issues/686)
- Decision [0163](../0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md)
- Decision [0164](../0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md)
