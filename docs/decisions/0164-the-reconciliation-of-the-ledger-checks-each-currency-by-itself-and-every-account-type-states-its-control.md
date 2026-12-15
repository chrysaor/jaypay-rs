# 0164. The reconciliation of the ledger checks each currency by itself, and every account type states its control

## Release

0.21.0

## Status

accepted

## Context

Decision [0163](0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) keeps each reconciliation of the ledger as a run with its findings. [#686](https://github.com/chrysaor/jaypay-rs/issues/686) names what the read itself does not check: `difference` puts the wallet balances in the place of the `WALLET` totals, so it is a cross-check and not a pure `SUM(ledger_line.amount)` for each currency. Some joins use the owner without the currency, and the sum of the holds names `KRW`. An entry with no lines, a new account type with no control, and a display limit that hides the count are not failures. The issue asks for pure invariants for each currency, the raw sum of the journal, the sum of each entry, no entry without lines, and balances and holds by account type, owner and currency, with `difference` kept as a named cross-check, for explicit control coverage of every `AccountType`, where a new kind fails a test until its polarity, owner, balance and hold policy and reconciliation are stated, and for counts that do not depend on a display limit.

On 2026-12-15 the owner decided that the new invariants gate payouts at once, after a check that the dev data has no empty entry, and that findings are aggregated by run, invariant and currency with a sample of 50, with cases to come with [#687](https://github.com/chrysaor/jaypay-rs/issues/687). This record holds what the second pull request of #686 builds.

## Options

For a line whose account type the code does not know, which the first pull request answered by failing the read:

- **A finding.** The run completes and names the types, their lines and their sums.
- **A failed run.** The run ends `FAILED` and `INCOMPLETE` and names nothing.

## Decision

A finding, because #686 asks that an unknown account type is found.

- **The journal for each currency.** `JOURNAL_NOT_ZERO` is a currency whose lines do not add up to 0, read as `SUM(ledger_line.amount)` by currency. `UNBALANCED_ENTRY` counts the entries whose lines of one currency do not add up to 0, so an entry whose lines of two currencies cancel each other is found in both. `EMPTY_ENTRY` counts the entries without a line. `UNKNOWN_ACCOUNT_TYPE` counts the lines of a currency on an account type the code does not know, and the run keeps their sums with the totals.
- **Balances and holds.** A wallet is compared with its account in the currency of the wallet, a balance row with the lines of its account type, owner and currency, and what each reserves with its open holds of the same currency. An open hold on an account that reserves nothing is a balance row that differs.
- **The cross-check.** `difference` stays as it is, the finding `DIFFERENCE_NOT_ZERO`, one sum over every currency of the journal with the `wallet` table in the place of the wallet accounts.
- **Coverage.** Each `AccountType` states its control in one exhaustive match: its side, debit or credit, the kind of its owner, whether its balance is kept in the journal only, in the wallet or in a balance row, where its holds are reserved, whether it has open items, and the invariants that reconcile it. A new kind does not compile until it states them, and a test fails when a stated control does not hold together. The code that refuses an owner, writes a balance row, opens a hold and gives the cross-check its signs reads the same statement.
- **Counts.** Every count is read apart from the rows that are listed, so it is right with nothing listed. A list and a sample hold up to 50 for each currency.
- **The gate.** The invariants this pull request adds, `JOURNAL_NOT_ZERO`, `EMPTY_ENTRY` and `UNKNOWN_ACCOUNT_TYPE`, gate at once, as the owner decided: a run that finds one is `MISMATCH`. `DIFFERENCE_NOT_ZERO`, `UNBALANCED_ENTRY` and `WALLET_DIFFERS` gate as before. `ACCOUNT_BALANCE_DIFFERS`, `RESERVED_DIFFERS` and `BANK_CLAIMS_DIFFER` stay watched, as decision 0163 left them.
- **Findings.** One row for each run, invariant and currency with a sample of 50, as the owner decided. `currency` is empty for `EMPTY_ENTRY` and for the two sums over every currency. `GET /ledger/reconciliation` answers the findings of its run. The gauge `jaypay_ledger_reconciliation_findings`, labelled `invariant` and `currency`, carries the count of each finding of the latest completed run, and the alert `LedgerInvariantBroken` reads it for the three new invariants.
- **The version.** `algorithm_version` is 2, and money migration `0041` lets a finding name the three new invariants.

## What we gave up

- payment-service still stops the payouts on the three numbers it reads, `difference`, `unbalancedEntries` and `mismatchedWalletCount`. A currency that does not add up to 0 always comes with an unbalanced entry, which stops them. An entry without lines or a line of an unknown account type alone gives `MISMATCH` and the alert, and stops a payout only once the settlement gate reads the result of the run, pull request 3 of #686.
- The cross-check is not split by currency, so two currencies can cancel each other in `difference`. The invariants of the journal find that case.
- `unbalancedEntries` counts an entry once for each currency in which it does not balance.
- With more than one currency a list holds up to 50 rows for each currency, not 50 in all.
- Each run reads `ledger_entry` and the entry keys of `ledger_line` once more, to find the entries without lines. The measurements of #686 say what that costs.
- A run kept with `algorithm_version` 1 has no currency in its findings.

## When to decide again

- When the settlement gate of #686 reads the result of the run: whether the watched invariants gate too.
- When a second currency holds money: whether the cross-check and the wallet balances are split by currency.
- When #687 keeps a case for each finding: what a sample still has to hold.

## Links

- [#686](https://github.com/chrysaor/jaypay-rs/issues/686)
- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- Decision [0163](0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md)
