# A payment ID alone could release a payout

## What happened

In the [#830](https://github.com/chrysaor/jaypay-rs/issues/830) tests, a ledger response with only the payment ID let payment-service ask the bank to send money. A response with matching amounts but no recording status did the same.

## Cause

A compatibility branch treated an absent `recorded` as acceptance and skipped the other payout checks. The supported ledger already reports whether it recorded the payout now or earlier.

## Fix

Require `NOW` or `BEFORE` and check both `amount` and `owed` against the request, along with the existing merchant, currency, offset and sent amount checks. Check that the entry belongs to the payment and that a new posting names its debit. Only a historical `BEFORE` reply may lack the debit reference. The separate confirmation endpoint keeps its own response contract.

## Why the checks missed it

The old fixture expected a bank request on a payment ID alone. It also used the same switch for an unrelated refund route failure.

## What changed so it is caught next time

The order-of-events simulator now answers from the posting it kept, including on a retry after a lost reply. Independent fixtures exercise incomplete payout evidence and a missing refund route. Payout tests check that the bank sees no request on a bad reply and exactly one after a valid retry.

## What an operator does with a cluster that ran the code

For a suspected incomplete reply, reconcile the ledger obligation and the bank outcome before retrying. A missing reply does not establish that money stayed at the bank.
