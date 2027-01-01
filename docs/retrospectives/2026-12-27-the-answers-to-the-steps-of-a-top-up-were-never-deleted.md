# The answers to the steps of a top-up were never deleted

## What happened

wallet-service keeps about seven rows in `outlast_inbox` for a top-up. The documents said it deletes them after 30 days. It deleted only the rows of the facts of the ledger, and the rows of the answers to its steps, most of the table, stayed for ever. After 389,000 top-ups the table held 2.7 million rows in 607 MB and a top-up took about twice as long, see [the measurement](../load.md#top-ups-on-a-ledger-of-300000-entries-measured-on-2026-12-27). No money state was wrong.

## Cause

outlast records the messages of a saga under a consumer of its own, `durably-saga:` and the kind. money-service deleted them with `forget_ended`, which deletes the ended sagas and their messages together. The saga then moved to wallet-service, which keeps its sagas because the list of top-ups reads them, so it did not call `forget_ended`. Its own round named one consumer, `ledger-entries`.

## Fix

The round deletes the rows of both consumers after 14 days, decision [0271](../decisions/archive/0.23.0/0271-wallet-service-forgets-every-message-it-handled-after-14-days.md). The sagas stay.

## Why the checks missed it

The test of the deletion wrote old rows of `ledger-entries` by hand and looked at those only. The table grows slowly on a small ledger, and the measurement of the large one was read as rows of 30 days, because the documents said so.

## What changed so it is caught next time

A test starts a top-up, reads under which consumers wallet-service writes, and fails when the round leaves an old row of any of them. It failed before the fix, with three of six rows deleted.
