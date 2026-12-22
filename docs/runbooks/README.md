# Runbooks

What an operator does, one page per subject. [../alerts.md](../alerts.md) says which alert leads to which action.

| Runbook | When to read it |
| --- | --- |
| [payment-budget.md](payment-budget.md) | Check decision and latency budgets across 28 complete UTC days |
| [rollout-dev.md](rollout-dev.md) | Rehearse a Dev rollout on synthetic payment counts |
| [settlement.md](settlement.md) | How a settlement run pays the merchants out, and what to do with a payout that did not end |
| [payout-stop.md](payout-stop.md) | Payouts are stopped, or have to be stopped or let go again |
| [payout-authority-cutover.md](payout-authority-cutover.md) | The stops of the payouts are handed over to money-service, once in each environment, `PayoutAuthorityInHandoverTooLong` |
| [payout-sender-cutover.md](payout-sender-cutover.md) | Rehearse sender cutover and rollback with payouts stopped |
| [payout-control-incarnation.md](payout-control-incarnation.md) | The database of money-service was restored, or payment-service and money-service disagree about the payout control, `PayoutAuthorityWithoutEnforcement` |
| [merchant-reconciliation.md](merchant-reconciliation.md) | The books of a merchant and the ledger disagree, and the merchant is held |
| [revgate.md](revgate.md) | Check revision comparisons with synthetic traces and counter snapshots |
| [refund-controls.md](refund-controls.md) | A refund waits for approval, or the limits of the refunds of a merchant change |
| [ledger-reconciliation.md](ledger-reconciliation.md) | The reconciliation of the ledger does not complete or minutes are not claimed, `LedgerNotReconciled`, `LedgerReconciliationSlotsMissed` |
| [bank-balance-checkpoint.md](bank-balance-checkpoint.md) | The checkpoint of the bank balance is not trusted or its repair does not move, `BankBalanceCheckpointMismatch`, `BankBalanceCheckpointRepairStuck`, `BankBalanceCheckpointReadsDiffer`, `BankBalanceCheckpointRebuildWaits`, `BankBalanceRecountStuck`, `BankBalanceCheckpointVerificationOwed` |
| [statement-continuity.md](statement-continuity.md) | Compare the opening balance of a saved statement with the previous day's close |
| [money-migrations.md](money-migrations.md) | money-service does not start, its bootstrap or its migration did not end, or its database was restored |
| [entry-not-posted.md](entry-not-posted.md) | An entry of the ledger was not posted, `EntryNotPosted` |
| [payout-obligation-unproven.md](payout-obligation-unproven.md) | A payout has no proved obligation, `PayoutObligationUnproven`, a refund the ledger cannot place, `RefundLineUnproven`, or a refund was recorded on the other side of the payout, `RefundLineAskedOtherwise` |
| [refund-line-by-ledger.md](refund-line-by-ledger.md) | The ledger is to decide whether a refund is before or after the payout, once in each environment, `RefundLineActivationWaits` |
| [approval-by-amount.md](approval-by-amount.md) | An action on money needs a second person |
| [wallet-top-ups.md](wallet-top-ups.md) | A step or a deadline of a top-up of wallet-service waits or gave up, `OutboxMessageWaits`, `DeadlineOverdue` or `DeadlineFailed` |
