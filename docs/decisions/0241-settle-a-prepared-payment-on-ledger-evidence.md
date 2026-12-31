# 0241. Settle a prepared payment on ledger evidence

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The [single sender](archive/0.22.0/0238-one-grant-for-one-simulated-payout.md) can confirm a payout in money-service while payment-service still shows `PAID`. A full return can reach the ledger before the first read. The existing movement reader excludes returns, holds and cancellations.

## Options

Using the bank response would settle some unconfirmed transfers. Recording an ordinary payout would create another path for a retry. Changing a returned payment back to `PAID` would make it eligible for payment again.

## Decision

A verified payment-service peer reads the [outcome](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayoutsoutcome) in one ledger snapshot. A confirmation uses the existing movement reader. A return requires both the original confirmation and its exact reversal. Missing or conflicting evidence leaves the claim open.

Payment-service locks the payment and checks the posted amount, merchant, destination, attempt, currency and original control version. It commits the movement number and the first transition to `SETTLED` together. A full return adds its distinct number in that commit or a later one. The merchant sees the return beside the original settlement. Reconciliation counts one payout and subtracts a return from confirmed funds. A repeated reply cannot change the first settlement time or clear a return.

## What we gave up

A lost reply delays settlement until the next successful read. Confirmed claims still need reads for later returns. If a reversal arrives between reads, the merchant books can disagree until the next read. Claims remain eligible for recovery when preparation is off. Older binaries cannot see the return flag. Keep writers fenced and retain the evidence during rollback.

## When to decide again

Measure the cost of reading past claims before enabling the sender. Keep 0.22.0 disabled. The [rehearsal](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md) uses synthetic accounts only.

## Links

- [Remaining payout connections](https://github.com/chrysaor/jaypay-rs/issues/995)
- [Original grant and reversal](https://github.com/chrysaor/jaypay-rs/pull/991)
