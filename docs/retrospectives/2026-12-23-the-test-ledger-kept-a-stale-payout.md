# The test ledger kept a stale payout after a refund

## What happened

The payment-service event-order test failed in [the CI run of #903](https://github.com/chrysaor/jaypay-rs/actions/runs/51271134121). A payment for one won was fully refunded. The test ledger also recorded a payout of one won. No transfer landed at the test bank.

## Cause

The first settlement could not reach the ledger. The ledger then refunded the payment and lost its reply. Settlement retried its old quote and lost the reply again. The test ledger accepted the old amount because it checked the debit without subtracting earlier refunds. The real ledger checks the amount still owed, as the [payout obligation tests](../../backend/services/money-service/tests/payout_obligations.rs) demonstrate for full and partial refunds.

## Fix

Before the first record the test ledger subtracts each refund on that debit made before payout, net of its fee reversal. An outdated quote gets HTTP 409 `PAYOUT_QUOTE_STALE`. A lost reply still hides the answer. Existing payout records keep their replay rules.

## Why the checks missed it

The generated sequence requires two different lost answers after the initial unavailable ledger. Seed `1382320123772686026` with 128 cases reproduced the failure. The same seven steps failed on develop without the round changes.

## What changed so it is caught next time

The [event-order tests](../../backend/services/payment-service/tests/orders_of_events.rs) run the seven steps on every invocation alongside the generated cases. The same money invariants apply after each step. The fixed sequence also checks that no bank attempt or transfer exists.
