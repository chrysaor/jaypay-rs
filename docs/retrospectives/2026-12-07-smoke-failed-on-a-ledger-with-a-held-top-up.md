# make smoke failed on a ledger with a held top-up

## What happened

`make smoke` failed on 2026-12-07 on the local stack with `the ledger does not reconcile the wallets with the bank`. money-service answered `difference: 0` in the same response.

## Cause

The check in `scripts/smoke.sh` added up the bank, the two clearing accounts, the wallets, the payables of the merchants and the fee revenue. `Reconciliation` of money-service also counts `RECHARGE_SUSPENSE`, `PAID_AHEAD_OF_BANK`, `MERCHANT_RECEIVABLES` and `ADJUSTMENTS`, which later issues added to the service and not to the script.

The traffic generator had left four held top-ups of 50000 and five refunds of 1000 paid ahead of the bank, so the check of the script was off by 195000.

## Fix

The check of the script adds up every account that `Reconciliation` uses, with the same signs.

## Why the checks missed it

The smoke run of CI starts a new stack, and the smoke run itself leaves no line in these accounts when it reaches the check. Only a stack that traffic ran on holds them.

## What changed so it is caught next time

Nothing runs the smoke check on a stack with traffic yet. [#343](https://github.com/chrysaor/jaypay-rs/issues/343) widens the end to end checks and [#344](https://github.com/chrysaor/jaypay-rs/issues/344) runs them under load.

## What an operator does with a cluster that ran the code

Nothing. The ledger was right, and only the script was wrong.
