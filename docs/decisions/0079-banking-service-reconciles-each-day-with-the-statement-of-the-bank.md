# 0079. banking-service reconciles each day with the statement of the bank

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

Nothing compared what JayPay recorded about the money it moved at the bank with what the bank booked. A transfer the bank paid that JayPay recorded as failed, a transfer JayPay recorded as paid that the bank never booked, or an amount the bank booked otherwise was found by nobody. [#33](https://github.com/chrysaor/jaypay-rs/issues/33) asks that the fake bank report the transactions and the balance of the company account, that once a day the records be matched with that statement by request id, that each item that does not match be stored as missing on one side or of another amount, that nothing be corrected automatically, and that the items be listed in the admin console. It leaves open which service runs the match: banking-service knows the bank, money-service holds the ledger. The owner asked that it work as a real payment service does: every difference has a named state and a handling, nothing ends in a state that says only that the answer is not known, and the action of a person records who, why and the evidence in the transaction of the change, kept from change and delete by a trigger.

A bank reports a closed business day in an end-of-day statement, such as camt.053 or MT940: an opening and a closing booked balance and one entry for each booking, with the bank's own transaction reference, the reference the sender gave, the amount and whether it credits or debits the account. A booking can fall on the next business day of the sender, so a reconciliation allows for a cut-off before it calls a transfer missing.

A bank also corrects a statement it issued. A camt.053 statement carries its own identification and an electronic sequence number, and a statement issued again for a period it already covered comes with a new identification, while many corrections reach the account as a reversal booked on a later day. The owner decided for [#33](https://github.com/chrysaor/jaypay-rs/issues/33) that a corrected statement is kept as a new revision beside the earlier one, that no revision is changed or deleted, that a reconciled day is asked for again for a set number of days, and that the day is then reconciled again with the revision in force, every change naming the revision behind it.

## Options

- Run the match in banking-service, which sends every transfer to the bank and keeps it in `bank_transfer` under the request id the bank also knows.
- Run it in money-service, against the `BANK` account of the ledger, whose entries are keyed by the flow and not by the request id of the bank transfer.

The plan for this change recommended banking-service, and it was built. The comparison of the balance of the bank with the `BANK` account of the ledger, the second half of the issue, is in money-service, decision [0080](0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md).

## Decision

- The pretend bank keeps the amount and both accounts of each transfer it receives, numbers each booking, and issues the statement of the company account for a day once that day ended in Asia/Seoul: the opening balance, the closing balance and one line for each transfer whose money moved, with its transaction number, request id, signed amount and booking time. A row of `pretend_bank_statement_hold` keeps the statement of a day back until a time, or for good, so a late or a missing statement can be shown.
- banking-service reconciles a day once it ended in `BANKING_STATEMENT_TIME_ZONE`, Asia/Seoul unless set, and `BANKING_STATEMENT_RECONCILE_AT`, 06:00 unless set, passed on the next day. Each instance checks every minute and reconciles every due day that is not reconciled, from the day before its first check on, so missed days are caught up. A statement is kept in `bank_statement` and `bank_statement_line` the first time it adds up, and a later run reads it from there.
- The run of a day matches each line of its statement and each transfer of that day and the day before with the transfer or the lines of the same request id, and looks again at every difference that is not resolved. A transfer with no line is judged only once the statement of the day after it is kept, so a transfer the bank books after midnight is no difference. The run takes a transaction-level advisory lock, so two instances write each result once, and the scheduled run skips a day another instance already reconciled. `bank_statement_run` keeps one row for each day with its outcome, `STATEMENT_NOT_ISSUED`, `BANK_DID_NOT_ANSWER`, `STATEMENT_DOES_NOT_ADD_UP`, `MATCHED` or `DIFFERENCES_FOUND`, and its attempts.
- A difference is `ONLY_AT_THE_BANK`, `ONLY_IN_OUR_RECORDS`, `AMOUNT_DIFFERS` or `BOOKED_TWICE_AT_THE_BANK`, with the status and signed amount of the transfer and the sum and count of the lines. It is `OPEN`, `INVESTIGATING` or `RESOLVED`. A later run resolves it as `MATCHED_LATER` when both sides agree, or as `SUPERSEDED` when the facts changed, and opens a new one for the new facts. An operator investigates it with a reason, or resolves it as `RESOLVED_BY_STAFF` with a reason code, a reason and the evidence in `reference`, which the database requires. Every change is a row of `bank_statement_difference_change` written in the transaction of the change. Triggers refuse any change or delete of those rows, of what a difference found and of a resolved difference, and of a kept statement. A difference a person resolved is not found again while its facts stay the same.
- A statement is kept by day and revision. The first statement of a day is revision 1. Once a day, for the reconciled days up to `BANKING_STATEMENT_RECHECK_DAYS` back from the last due day, 5 unless set and 0 to 31, banking-service asks the bank for the statement again. A statement whose balances, or the transaction numbers and amounts of whose lines, differ from the revision it holds is kept as the next revision with the time it was received, and the day is reconciled again with it. The newest revision is in force, through the views `bank_statement_in_force` and `bank_statement_line_in_force`, which the run and the balance read. A difference the correction answers is resolved as `CORRECTED_BY_THE_BANK`, a difference whose facts changed is `SUPERSEDED`, and one found again on facts that a person resolved names that difference in `follows_difference_id` and is `OPEN` for a person again. Each difference and each change by `SYSTEM` names its revision, and `bank_statement_run` keeps the revision it reconciled with, `rechecks` and `last_rechecked_at`. `GET /banking/statement-reconciliation/statements/{day}` lists the revisions, which one is in force, when each was received and the lines added, removed or of another amount and the balances that moved. The pretend bank corrects a booking through a row of `pretend_bank_booking_correction`, which books another amount or takes the booking off.
- `jaypay_bank_statement_differences_unresolved` raises `BankStatementDifferencesUnresolved`, and `jaypay_bank_statement_days_not_reconciled` raises `BankStatementNotReconciled` after 6 hours. Staff read the days and the differences on the Bank statement page of the admin console, and an operator acts there.

## What we gave up

- The balance of the bank is compared with the `BANK` account of the ledger by decision [0080](0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md). An item that stays in the direct top-up clearing is still found by neither.
- A correction the bank issues after `BANKING_STATEMENT_RECHECK_DAYS` is not read. 5 days was chosen for this change and is not a figure the bank gave. A correction booked as a reversal on a later day is matched on that day, not on the day it corrects.
- Two statements are the same revision when their balances and the transaction numbers and amounts of their lines agree. A change of only the booking time or the request id of a line makes no new revision.
- The pretend bank keeps one row for each request id, so it never books a request twice, and `BOOKED_TWICE_AT_THE_BANK` is reached only by the domain test.
- The day of a transfer is the day it was requested, and the business day of the bank is fixed at Asia/Seoul in the pretend bank, so `BANKING_STATEMENT_TIME_ZONE` has to name the zone of the bank.
- No action corrects the money. An adjustment entry is [#34](https://github.com/chrysaor/jaypay-rs/issues/34).
- The page lives in the admin console. It moves to the settlement site of [#35](https://github.com/chrysaor/jaypay-rs/issues/35) once that site is merged.

## When to decide again

- When the ledger is to be reconciled with the balance of the bank, which may move the match to money-service or add a second one there.
- When a real bank is connected, whose statement format, business day and corrections replace those of the pretend bank, and whose practice for reissued statements sets `BANKING_STATEMENT_RECHECK_DAYS`.

## Links

- [#33](https://github.com/chrysaor/jaypay-rs/issues/33)
