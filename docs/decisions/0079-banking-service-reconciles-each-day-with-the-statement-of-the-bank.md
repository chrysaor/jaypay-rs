# 0079. banking-service reconciles each day with the statement of the bank

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Nothing compared what JayPay recorded about the money it moved at the bank with what the bank booked. A transfer the bank paid that JayPay recorded as failed, a transfer JayPay recorded as paid that the bank never booked, or an amount the bank booked otherwise was found by nobody. [#33](https://github.com/chrysaor/jaypay-rs/issues/33) asks that the fake bank report the transactions and the balance of the company account, that once a day the records be matched with that statement by request id, that each item that does not match be stored as missing on one side or of another amount, that nothing be corrected automatically, and that the items be listed in the admin console. It leaves open which service runs the match: banking-service knows the bank, money-service holds the ledger. The owner asked that it work as a real payment service does: every difference has a named state and a handling, nothing ends in a state that says only that the answer is not known, and the action of a person records who, why and the evidence in the transaction of the change, kept from change and delete by a trigger.

A bank reports a closed business day in an end-of-day statement, such as camt.053 or MT940: an opening and a closing booked balance and one entry for each booking, with the bank's own transaction reference, the reference the sender gave, the amount and whether it credits or debits the account. A booking can fall on the next business day of the sender, so a reconciliation allows for a cut-off before it calls a transfer missing.

## Options

- Run the match in banking-service, which sends every transfer to the bank and keeps it in `bank_transfer` under the request id the bank also knows.
- Run it in money-service, against the `BANK` account of the ledger, whose entries are keyed by the flow and not by the request id of the bank transfer.

The plan for this change recommended banking-service, and it was built. The comparison of the balance of the bank with the `BANK` account of the ledger, the second half of the issue, was not built in this change.

## Decision

- The pretend bank keeps the amount and both accounts of each transfer it receives, numbers each booking, and issues the statement of the company account for a day once that day ended in Asia/Seoul: the opening balance, the closing balance and one line for each transfer whose money moved, with its transaction number, request id, signed amount and booking time. A row of `pretend_bank_statement_hold` keeps the statement of a day back until a time, or for good, so a late or a missing statement can be shown.
- banking-service reconciles a day once it ended in `BANKING_STATEMENT_TIME_ZONE`, Asia/Seoul unless set, and `BANKING_STATEMENT_RECONCILE_AT`, 06:00 unless set, passed on the next day. Each instance checks every minute and reconciles every due day that is not reconciled, from the day before its first check on, so missed days are caught up. A statement is kept in `bank_statement` and `bank_statement_line` the first time it adds up, and a later run reads it from there.
- The run of a day matches each line of its statement and each transfer of that day and the day before with the transfer or the lines of the same request id, and looks again at every difference that is not resolved. A transfer with no line is judged only once the statement of the day after it is kept, so a transfer the bank books after midnight is no difference. The run takes a transaction-level advisory lock, so two instances write each result once, and the scheduled run skips a day another instance already reconciled. `bank_statement_run` keeps one row for each day with its outcome, `STATEMENT_NOT_ISSUED`, `BANK_DID_NOT_ANSWER`, `STATEMENT_DOES_NOT_ADD_UP`, `MATCHED` or `DIFFERENCES_FOUND`, and its attempts.
- A difference is `ONLY_AT_THE_BANK`, `ONLY_IN_OUR_RECORDS`, `AMOUNT_DIFFERS` or `BOOKED_TWICE_AT_THE_BANK`, with the status and signed amount of the transfer and the sum and count of the lines. It is `OPEN`, `INVESTIGATING` or `RESOLVED`. A later run resolves it as `MATCHED_LATER` when both sides agree, or as `SUPERSEDED` when the facts changed, and opens a new one for the new facts. An operator investigates it with a reason, or resolves it as `RESOLVED_BY_STAFF` with a reason code, a reason and the evidence in `reference`, which the database requires. Every change is a row of `bank_statement_difference_change` written in the transaction of the change. Triggers refuse any change or delete of those rows, of what a difference found and of a resolved difference, and of a kept statement. A difference a person resolved is not found again while its facts stay the same.
- `jaypay_bank_statement_differences_unresolved` raises `BankStatementDifferencesUnresolved`, and `jaypay_bank_statement_days_not_reconciled` raises `BankStatementNotReconciled` after 6 hours. Staff read the days and the differences on the Bank statement page of the admin console, and an operator acts there.

## What we gave up

- The balance of the bank is compared with nothing in the ledger, so a ledger entry without a transfer, or an item that stays in a clearing account, is not found by this reconciliation. Gap 13 of [flow-states.md](../flow-states.md).
- The statement is kept as the bank first issued it. A statement the bank corrects later is not read again.
- The pretend bank keeps one row for each request id, so it never books a request twice, and `BOOKED_TWICE_AT_THE_BANK` is reached only by the domain test.
- The day of a transfer is the day it was requested, and the business day of the bank is fixed at Asia/Seoul in the pretend bank, so `BANKING_STATEMENT_TIME_ZONE` has to name the zone of the bank.
- No action corrects the money. An adjustment entry is [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- The page lives in the admin console. It moves to the settlement site of [#35](https://github.com/chrysaor/jaypay-rs/issues/35) once that site is merged.

## When to decide again

- When the ledger is to be reconciled with the balance of the bank, which may move the match to money-service or add a second one there.
- When a real bank is connected, whose statement format, business day and corrections replace those of the pretend bank.

## Links

- [#33](https://github.com/chrysaor/jaypay-rs/issues/33)
