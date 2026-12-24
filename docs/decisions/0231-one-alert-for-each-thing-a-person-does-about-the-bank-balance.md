# 0231. One alert for each thing a person does about the bank balance

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

Prometheus has 128 alert rules, and 21 of them are of the comparison of the bank balance. Several of those tell one step each of the checkpoint, which decides nothing: the owner put its activation off on 2026-12-24. The owner finds 128 alerts more than a person can act on, and asked on 2026-12-25 what can be reduced before 0.23.0, where [#939](https://github.com/chrysaor/jaypay-rs/issues/939) goes through all of them.

The code of the checkpoint cannot go yet. The matching by item reads the balance of the ledger from what the comparison writes with it, and the scan for lines added to an entry later runs inside it.

## Options

1. Leave the 21 alerts until 0.23.0.
2. Join the alerts that have one cause or lead to the same action, and leave the metrics as they are.
3. Remove the code of the checkpoint with its alerts.

## Decision

Option 2, approved by the owner on 2026-12-25. The 21 alerts become 14.

- `BankBalanceCheckpointNotTrusted` replaces `BankBalanceCheckpointDiffers`, `BankBalanceCheckpointMismatch`, `BankBalanceCheckpointRebuildWaits`, `BankBalanceCheckpointRepairStuck` and `BankBalanceCheckpointVerificationOwed`. A repair and its candidate exist only while the checkpoint is quarantined, so the alert rings before either could wait.
- `BankBalancePastDaysBehind` replaces `BankBalanceLateEntriesNotChecked`, `BankBalanceRevisionWorkOld` and `BankBalanceRecountStuck`.
- `BankBalanceShadowFailed` goes. A comparison that could not read its checkpoint keeps no generation and no watermark, which a constraint of `bank_balance_observation` holds, so `BankBalanceDayNotRevisable` fires for the same day, over the same 35 days and a day earlier.
- The alerts about money, about lines added to an entry later, about two reads of a closed ledger that differ and about a database that went back stay as they are.

## What we gave up

- The alert does not name the cause. The runbook lists what to read.
- A second cause that joins while the alert already fires is no new alert, only its repeat. A day that differed holds `BankBalanceCheckpointNotTrusted` for 35 days, so a quarantine in that time shows in the metrics and in the state of the checkpoint alone.
- An old revision or recount is told one hour later.

## When to decide again

Before the checkpoint decides a comparison, or when it is removed.

## Links

- [#939](https://github.com/chrysaor/jaypay-rs/issues/939)
- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
- Decision [0186](archive/0.21.0/0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md)
