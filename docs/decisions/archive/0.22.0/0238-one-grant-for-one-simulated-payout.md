# 0238. One grant for one simulated payout

## Release

0.22.0

## Status

accepted

## Context

A reply can disappear after the ledger commits a grant. Another payment worker can take over, or the merchant can change accounts while the reply is in flight. The earlier preparation route could consume a grant without exercising the bank or a return.

## Options

A retry through the ordinary transfer route could pay twice. Building more simulated bank states would add cases without settling whether one verified movement reaches the ledger once.

## Decision

Payment records its choice before the payout posting and claims preparation before calling banking. Banking keeps the original account and control version. Only the caller that receives the first grant can book the transfer in the existing simulated bank. Repeats inquire. The ledger confirms a verified movement once. After acknowledgement, a linked full return with reversed accounts and a distinct number can produce one separate reversal. Partial or conflicting proof stays on hold. Neither a return nor silence grants permission again.

## What we gave up

A crash after the claim can leave an unpaid item for review. An acknowledgement from banking cannot close the payment. Old writers must stay isolated because they cannot see the claim. All switches default to off. The [cutover runbook](https://github.com/chrysaor/jaypay-rs/blob/v0.22.0/docs/runbooks/payout-sender-cutover.md) covers rollback.

## When to decide again

Review before any live connection or a change to the evidence required for a return.

## Links

- [Single payout sender](https://github.com/chrysaor/jaypay-rs/issues/731)
- [Additional simulation cases](https://github.com/chrysaor/jaypay-rs/issues/988)
