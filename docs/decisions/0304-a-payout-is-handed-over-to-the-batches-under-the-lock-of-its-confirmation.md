# 0304. A payout is handed over to the batches under the lock of its confirmation

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The list of inputs says which payout goes into a batch, [0301](0301-the-list-of-inputs-says-which-payout-goes-into-a-batch.md). A payout that was recorded for the old sender is not on it. The third plan of the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), approved by the owner on 2026-12-31, hands such a payout over once, when every attempt was proved not sent, with a receipt tied to the payment, the amount, the evidence and the run.

The ledger keeps no trace of an attempt that was not sent. The code of the batches reads neither the reservation of a single grant nor the hold on its evidence, and the service can only insert into the list. So a row that should not be there cannot be taken back, and one row a batch does not take as it is stops the draft of the whole merchant.

## Options

1. Let payment-service insert the row when it judged the payout.
2. A command of the ledger that checks what the ledger knows and keeps a receipt.
3. Record the payout again for a batch, as a new obligation.

## Decision

Option 2, `POST /ledger/payout-batches/handovers`.

- The locks, in this order: the control row shared, the order of the merchant, the payout. The confirmation of the old sender and the single grant take the lock of the payout, so a payout is handed over or confirmed and never both. No other place takes the lock of the payout together with a lock of the batches, so the order is new and has no cycle. The place in the order is given under the lock of the order, after every target that was closed.
- `HandoverSeen::judged` in the domain decides from what was read under the locks. A receipt that matches the request answers as before, whatever changed since. A receipt that differs refuses.
- It is written only after the closure of the single grant, [0300](0300-the-single-grant-of-the-ledger-is-closed-under-the-lock-of-the-budget.md), and while a block of the staff stops the payouts.
- It refuses everything a batch would stop on or would not see: a payout of another incarnation or without the command that payment-service sends, a reservation, a hold, a confirmation, a return and a claim that it was paid twice. A payout with a reservation is refused even when the reservation was cancelled, because a movement that comes late would be held where no batch reads it.
- The receipt is the table `payout_handover`, which the service can insert and read. It keeps the request ids of the attempts as the caller proved them. The ledger does not ask the bank, because no call to another service runs while a transaction is open, and the proof is [0303](0303-a-transfer-of-the-old-sender-is-proved-by-the-record-and-the-bank-after-the-closure.md).

Option 1 writes into the tables of another service. Option 3 needs a second obligation for one payment, which the primary key and the entry of the ledger forbid.

## What we gave up

- A payout that had a single grant stays with the old sender, and a person decides about it. Such grants were made only by the prepared path of 0.22.0, which no environment in this repository turns on.
- The ledger trusts the attempts the caller names. payment-service is the only caller, with a proven identity.
- The handover does not count the payouts of the merchant. That a merchant would have more than 10,000 in one batch is forecast before the closure.

## When to decide again

When the old sender and its tables are removed, or when a payout with a cancelled single grant has to be handed over.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The route](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/api-contract.md#post-ledgerpayout-batcheshandovers), [the states](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/flow-states.md#the-handover-of-a-payout-to-the-batches), [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md#the-handover-of-a-payout-at-the-ledger)
