# A balanced bank statement could contain a duplicate transaction

## What happened

A test supplied two credits of 200 with the same transaction number, an opening balance of 1,000 and a closing balance of 1,400. The statement passed validation. The defect was reproduced with a test fixture during the work on [#687](https://github.com/chrysaor/jaypay-rs/issues/687).

## Cause

Validation checked the opening balance plus the net amount of the supplied lines. It accepted repeated transaction numbers and could also accept an omitted debit and credit of equal amounts. If a duplicate reached the statement store, the line insert skipped it on conflict, which could leave the stored line count and balances inconsistent with the stored lines.

## Fix

Check the transaction numbers and the net, credit and debit amounts before storing a statement. The fake bank calculates the count and totals directly from its bookings in the same snapshot as the detailed line query. A line conflict fails the stored revision as a whole.

## Why the checks missed it

The fake bank stores each booking under a unique transaction number. The former balance tests covered arithmetic but accepted two distinct lines with the same transaction number.

## What changed so it is caught next time

The tests reject repeated transaction numbers and statements whose line count or gross amounts disagree with the bank totals. They also cover an initial answer missing offsetting bookings, a valid retry and a failed recheck after a valid revision.

## What an operator does with a cluster that ran the code

The duplicate was reproduced in a fixture. If a stored statement is suspected to be incomplete, compare its lines with the bank records before relying on it for reconciliation.
