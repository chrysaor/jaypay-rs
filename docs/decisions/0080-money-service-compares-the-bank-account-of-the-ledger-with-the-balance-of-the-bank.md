# 0080. money-service compares the BANK account of the ledger with the balance of the bank

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Decision [0079](0079-banking-service-reconciles-each-day-with-the-statement-of-the-bank.md) matched the statement of the bank with the transfers of banking-service, and left the second half of [#33](https://github.com/chrysaor/jaypay-rs/issues/33) open: the balance of the bank was compared with nothing in the ledger, so a ledger entry without a transfer was found by nobody, Gap 13 of [flow-states.md](../flow-states.md). The owner asked that the closing balance of the bank be compared with the `BANK` account of the ledger, that money-service compare it and banking-service answer through an internal route, that both use the same zone and the same end of the day, and that the calls follow the HTTP client of `jaypay_common` and the header `X-JayPay-Service`. A gap that work in flight explains is kept under its own name, and a gap nothing explains is an `OPEN` difference that a person investigates and resolves with a reason and the evidence, every change kept in a table that a trigger keeps from change and delete. No state ends in not knowing: a statement not yet reconciled and a banking-service that does not answer are named and asked again. Nothing corrects the ledger by itself, which is [#34](https://github.com/chrysaor/jaypay-rs/issues/34). The owner also decided that the comparison uses the closing balance of the revision of the statement in force.

## Options

Only one was recorded: money-service compares, with an internal route of banking-service.

## Decision

- banking-service answers `GET /banking/statement-reconciliation/balance?after=<day>` for the first day after `after`: `NOTHING_YET` before any statement, `NOT_DUE_YET`, `NOT_RECONCILED` with the outcome of its run, or `RECONCILED` with the revision in force, the cut-off at the end of that day in `BANKING_STATEMENT_TIME_ZONE`, the closing balance, the sum of the differences of the statement, what the bank booked after the cut-off for transfers of that day or before, what moved before the first statement, and what the bank moved for remittances, payouts and everything else up to the cut-off. It answers `RECONCILED` only when every day from the first statement on is kept and reconciled.
- Each minute money-service takes the advisory lock `bank_balance_comparison` and compares up to 31 days after the last one it compared. It reads the `BANK` account at the cut-off in one transaction, in four families by the key of the entry: openings, remittances, payouts and the rest. The gap of each family between the ledger and what the bank moved is explained up to what was in flight at the cut-off within 2 days: payouts recorded and not confirmed, remittances not sent or not confirmed, and top-ups not credited or recharges held. What is left over, with the opening balances before the first statement, is `unexplained`.
- `bank_balance_comparison` keeps one row for each day: `AGREES` when the ledger equals the bank, `EXPLAINED` when the gap is all explained, `DIFFERENCE_FOUND` when `unexplained` is not 0, each with its figures and the revision of the statement, or `STATEMENT_NOT_RECONCILED` and `BANKING_DID_NOT_ANSWER` with the attempts until it compares. A finished comparison does not change.
- A `DIFFERENCE_FOUND` opens a `bank_balance_difference`, `OPEN`, `INVESTIGATING` or `RESOLVED`. A later day whose gap is all explained closes the open ones before it as `CLOSED_BY_A_LATER_DAY`. An operator investigates one with a reason, or resolves it as `RESOLVED_BY_STAFF` with a reason code, a reason and the evidence in `reference`, which the database requires. Every change is a row of `bank_balance_difference_change` in the transaction of the change, and triggers refuse any change or delete of those rows and of what a difference found.
- `jaypay_bank_balance_differences_unresolved` raises `BankBalanceDifferencesUnresolved`, and `jaypay_bank_balance_days_not_compared` raises `BankBalanceNotCompared` after 6 hours. Staff read the comparisons and the differences in the section Balance of the bank of the Bank statement page of the admin console, and an operator acts there.

## What we gave up

- Nothing corrects the ledger. An adjustment entry is [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- Work in flight counts only within 2 days of the cut-off, and errors of one family that cancel each other out are not seen.
- The direct top-up clearing is not the `BANK` account, so an item that stays there is not compared.
- The top-ups not credited mix direct top-ups and failed increases, which can make the range of the explained gap wider than it is.
- A `confirmed:` transfer that is neither a remittance nor a payout counts with the rest and has no range in flight.
- `BANKING_DID_NOT_ANSWER` is written only for a day that already has a row. Before that a failure only logs.
- A day compared before the bank corrected its statement is not compared again. The later days read the corrected statement, so a difference the correction answers closes on a later day.

## When to decide again

- When [#34](https://github.com/chrysaor/jaypay-rs/issues/34) brings adjustment entries, which a resolution may then point to.
- When the direct top-up clearing is closed by the bank transfers, which brings it into the comparison.

## Links

- [#33](https://github.com/chrysaor/jaypay-rs/issues/33)
- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
