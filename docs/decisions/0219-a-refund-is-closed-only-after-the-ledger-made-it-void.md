# 0219. A refund is closed only after the ledger made it void

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

A staff member can close a refund whose payer has no wallet. The close gives the amount back to what is refundable. An earlier attempt of the same refund can still be under way in money-service, or can have recorded it without an answer. Then the payer has the money, and the next refund pays it again, see [#913](https://github.com/chrysaor/jaypay-rs/issues/913).

## Options

1. Ask the ledger what it recorded of the refund, and close it when there is nothing.
2. Make the refund void in the ledger, and close it when the ledger says that it is.

## Decision

Option 2. An answer of option 1 is old the moment it is given: an attempt that is under way records the refund right after it, and the issue asks that a late attempt after a close records nothing.

- The void takes the lock of the debit that every refund of the payment takes. That holds because payment-service, the only caller, names the debit by the payment. So the ledger holds an entry or a void of a refund and never both.
- `ledger_command` keeps the void under a scope of its own, `PAYMENT_REFUND_VOID`. No table changes, and [`POST /ledger/refund-records`](../api-contract.md#post-ledgerrefund-records) still answers `NOTHING` for such a refund.
- payment-service keeps who closes the refund, with the reason and the reference, as `REFUND_CLOSE_STARTED` before it asks for the void. So a void without a close still says whose it is.
- payment-service closes only after `VOIDED`. `RECORDED` refuses the close, and any other answer, a timeout or a 404 of an older money-service is no answer.
- When the void is kept and payment-service stops before the close, the refund keeps waiting. Closing it again finishes it. Asking again gets `REFUND_VOIDED` and ends it as closed by staff.

It is the way a [payment in review](archive/0.15.0/0091-a-payment-in-review-is-closed-by-voiding-its-debit-first.md) is closed.

## What we gave up

A refund cannot be closed while money-service does not answer. A void cannot be taken back, so a payer who gets a wallet again needs a new refund. An instance of money-service from before this change does not read voids, so during its rollout a late attempt that reaches the old instance can still record the refund. An instance of payment-service from before this change closes without a void, so staff close no refund until the rollout of both ended. The [check of the refunds](https://github.com/chrysaor/jaypay-rs/issues/688) reports such a refund.

## When to decide again

When another state of a refund can be closed by staff.

## Links

- [#913](https://github.com/chrysaor/jaypay-rs/issues/913)
- [0091](archive/0.15.0/0091-a-payment-in-review-is-closed-by-voiding-its-debit-first.md), the void of a debit
