# 0243. Banking records the approval with the transfer

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

Restricting ordinary transfers during payout preparation requires an approval. Only remittance-service knows when the sender's debit has succeeded. Only banking-service can serialize a new transfer with a void or a payout using the same request key.

## Options

Remittance-service could request an approval in a separate call. A crash between calls would leave an approval without a transfer. Trusting the transfer body alone would let a caller choose terms without checking the debit.

## Decision

Banking-service verifies the direct caller. Before locking a new request, it reads the committed bank remittance from remittance-service. The remittance must be in `TRANSFERRING` after debit. Banking checks the transfer key, company source, destination and amount. Under the request lock it checks for conflicting records and writes the approval, transfer and admission together. It checks the terms again when taking a sending lease. An older transfer cannot acquire admission on retry.

A void that wins the lock prevents a late proof from admitting a transfer. If the transfer wins, the existing rules for closing a transfer apply. A lost answer calls for inquiry with the same key.

## What we gave up

A new transfer depends on a second service call. An unavailable reader leaves the outcome unresolved. The reader shares capacity with the original request. If all slots are taken, proof reads can fail until traffic eases. Preparation and proof reading stay off by default. Follow the [cutover runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md) to isolate older writers and preserve evidence during rollback.

## When to decide again

Review before changing when a debit becomes final or allowing another service to originate an ordinary transfer.

## Links

- [Remaining payout connections](https://github.com/chrysaor/jaypay-rs/issues/995)
- [Transfer proof](../api-contract.md#post-remittancetransfer-proof)
