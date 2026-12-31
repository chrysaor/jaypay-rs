# A run without a number left a handover asked for good

## What happened

The review of [#1205](https://github.com/chrysaor/jaypay-rs/pull/1205) found that the closure of the old payouts took a `runId` of zeros only and then answered `ASKED` each time, as if the ledger were away. The handover of a payout, which was on `main` already, did the same and worse: it keeps the run at the payment before it asks the ledger, and a later request with another run is refused, so that payment could never be handed over. No environment had the handover on, and it is in no release.

## Cause

payment-service took every text that parses as a UUID. money-service refuses the one of zeros with 400. payment-service reads every answer of the ledger that it does not know as no answer, which is right for an outage and wrong for an input the ledger never takes.

## Fix

The closure, the handover and the seed of the payout accounts read the run by one function, which refuses the UUID of zeros with 400 `INVALID_REQUEST` before anything is written.

## Why the checks missed it

The tests of both sides sent a run that is no UUID and a missing one. The stub of the ledger in the tests of payment-service takes every run, so it did not show that the real one is stricter.

## What changed so it is caught next time

Each of the three requests has a test with that run. One function reads it, so a fourth request does not have to know the rule. The stub is still laxer than the ledger, and the rehearsal of the cutover runs the two real services together.
