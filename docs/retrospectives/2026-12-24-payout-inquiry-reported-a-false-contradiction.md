# A payout inquiry could report a contradiction before the bank answered

## What happened

The isolated movement inspection from [#929](https://github.com/chrysaor/jaypay-rs/pull/929) reported a contradiction on `develop` in two cases. An inquiry had found no transfer before the bank received and moved it. In another test the transfer was already proven, and a new inspection supplied the wrong company account.

## Cause

The classifier treated an earlier `NEVER_RECEIVED` observation as incompatible with later movement. It also checked for a reported movement after proof had failed without checking which company account the bank had on the receipt.

## Fix

An earlier missing reply can precede receipt of the transfer. When the receipt identifies the company account, the classifier checks that account before reporting a contradiction. A subsequent matching `LANDED` observation can establish proof.

## Why the checks missed it

The tests covered missing evidence and conflicting observations. They did not inspect the state between a delayed movement and its next reply or repeat a proven lookup with a different company account.

## What changed so it is caught next time

The [database tests](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/backend/services/banking-service/tests/payout_attempts/evidence_case.rs) reproduce both sequences and verify that they open no evidence case. They also verify that competing submissions keep one committed assignment and deadline.
