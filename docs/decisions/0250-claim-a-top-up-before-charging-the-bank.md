# 0250. Claim a top-up before charging the bank

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The old wallet workflow read how the ledger used a top-up's request id, checked its member and bank account, then charged the bank. Between the read and the charge, another balance change could take that id. The bank could move the charge even though the ledger would then refuse the wallet credit. Removing the old money-service top-up saga left this race with other balance changes.

## Options

- Add a saga state for the ledger claim and give it its own deadline.
- Keep the account-check state and use separate messages for the account check and the ledger claim.

## Decision

The owner approved the existing state and a separate claim message. The ledger claims the id for wallet-service under the same unique constraint as a balance change. A claim can only grant a pending top-up for the same member and amount. The wallet saga binds the bank account to that same order and only queues the charge when the claim reply is handled in the account-check state.

The claim moves no money. A lost answer is retried under the same id. The existing deadline and reply handler compete for the saga row. If the deadline wins before the charge is queued, the saga voids its claim and ignores the late approval. A conflicting owner is left alone. The bank's existing inquiry, cancellation and reconciliation paths handle uncertainty once the charge is queued.

The upgrade drops the legacy listing route used to certify the first handover in 0.21.0. The old top-up inquiry stays available to compatible wallet versions and historical reviews. See the [wallet runbook](../runbooks/wallet-top-ups.md#switch-to-the-ledger-claim).

## Validation

The [models](../models/top-up-claim/README.md) check 139 reachable states for the claim and 16 for the switch. A simulated bank call went through once before the change when another flow took the id. The [regression](../testing.md#wallet-service) expects zero calls in that case. The original deadline still applies if its handler retries. A second request with a member number written with leading zeros is rejected before a charge because the ledger stores a numeric member id.

A pending claim has no financial entry. The check of a refused claim uses the ledger's evidence of a separate balance change. It preserves an unexplained disagreement for investigation. An id taken by a reversal alone can still need investigation because its command belongs to a separate scope.

## What we gave up

A new top-up takes one more call to the ledger. The same saga, status codes and bank idempotency key remain in use. The claim and its failure reason require a compatible wallet version for recovery. The procedure to reconcile a historical unowned charge remains available.

## When to decide again

Revisit the historical review and retirement read when every supported deployment and recovery image can produce the same evidence without it.

## Links

- [#706](https://github.com/chrysaor/jaypay-rs/issues/706)
- [0239](archive/0.22.0/0239-money-service-loses-the-saga-of-its-old-top-ups-and-keeps-two-reads-and-the-tables-until-0-23-0.md)
