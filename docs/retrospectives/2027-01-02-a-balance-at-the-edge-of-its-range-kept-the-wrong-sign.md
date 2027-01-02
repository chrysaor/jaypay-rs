# A balance at the edge of its range kept the wrong sign

## What happened

The reading of the ledger adds the wallets of all currencies in 128 bits and holds the result at the edge of a 64-bit amount when it does not fit. For a total below that edge, such as the wallets of two currencies with 6e18 each, the balance of the wallets came out negative in a release build. A build with overflow checks ended with a panic. No amount of this size was ever posted.

## Cause

`Polarity::balance` turned a credit total into a balance with a plain minus. The lowest 64-bit number has no positive counterpart, and that number is exactly what the edge gives for a credit account. The code is from 2026-12-15.

The kept sum of #689 repeated the mistake in another form: it added the wallets of all currencies in 64 bits.

## Fix

The sign is changed with `saturating_neg`, and the kept sum adds and compares in 128 bits.

## Why the checks missed it

The edge was added for the sum of the differences, which is not negated afterwards. No test read a ledger whose currencies fit one by one and not together. The Codex review of #1285 found the second form, and the test written for it failed in the first one.

## What changed so it is caught next time

`wallets_whose_currencies_together_leave_the_range_of_one_amount_are_compared` reads such a ledger both ways in a build with overflow checks.
