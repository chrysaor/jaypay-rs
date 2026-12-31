# The rehearsal took the first attempt for the one that paid

## What happened

The first run of the cutover rehearsal on `main` after [#1212](https://github.com/chrysaor/jaypay-rs/pull/1212) [failed](https://github.com/chrysaor/jaypay-rs/actions/runs/52945792501). It expected the old sender to have paid the merchant with the request `settlement-1`, and found one transfer of the same amount with `settlement-1-2`. The money left once.

## Cause

Both instances of payment-service ran the settlement in the same 60 milliseconds. One had stored the first attempt and was about to send it. The other found the attempt open and asked the bank, which had received nothing yet. banking-service then cancels the request id at the bank, so that a late transfer cannot arrive, and the attempt ends `NOT_SENT`. The transfer of the first instance was refused under that id, and the second attempt paid. That is what the sender is meant to do. The rehearsal wrote the request id of the first attempt into four assertions and assumed a single attempt in a fifth.

## Fix

The rehearsal reads the attempts payment-service stored and takes the request id of the last one.

## Why the checks missed it

Three local runs in a row and the run of the pull request had no second attempt. A second attempt had been seen once while the rehearsal was written, and was noted as unexplained instead of being followed to its cause.

## What changed so it is caught next time

A self-test gives the rehearsal a payment with a second attempt. The rehearsal fails when a second attempt follows one that was not proved as not sent, so a second transfer beside a first that may have moved money is still a failure.
