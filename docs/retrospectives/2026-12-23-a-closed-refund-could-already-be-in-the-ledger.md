# A closed refund could already be in the ledger

## What happened

Reading the code for the check of the refunds showed that staff could close a refund that the ledger had recorded, see [#913](https://github.com/chrysaor/jaypay-rs/issues/913). The amount became refundable again, so a second refund could pay the payer twice. Nothing shows that it happened.

## Cause

The close changed only the database of payment-service. It trusted the last answer of the ledger, that the payer has no wallet. That answer belongs to one attempt. An earlier attempt that got no answer can record the refund later.

## Fix

The close first makes the refund void in the ledger, under the lock that a refund takes. The ledger answers that the refund is void, and then no attempt records it, or that it is recorded, and then it is not closed.

## Why the checks missed it

The tests closed a refund whose only attempt had been answered. The ledger of the tests had no way to record an attempt after a later one was refused.

## What changed so it is caught next time

[`refunds.rs`](../../backend/services/payment-service/tests/refunds.rs) loses the answer of the first attempt, lets a later one find no wallet and then lets the first arrive. The test failed before the change with a closed refund that the ledger held. [`refund_voids.rs`](../../backend/services/money-service/tests/refund_voids.rs) lets a refund and its void wait for each other in both orders.
