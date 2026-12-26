# Runbooks

What an operator does, one page per subject. [../alerts.md](../alerts.md) says which alert leads to which action.

| Runbook | When to read it |
| --- | --- |
| [release-flow.md](release-flow.md) | Choose a branch, make a release, bring a fix into it, or correct a published version |
| [payment-budget.md](payment-budget.md) | Check decision and latency budgets across 28 complete UTC days |
| [rollout-dev.md](rollout-dev.md) | Rehearse a Dev rollout on synthetic payment counts |
| [settlement.md](settlement.md) | How a settlement run pays the merchants out, and what to do with a payout that did not end |
| [payout-stop.md](payout-stop.md) | Payouts are stopped, or have to be stopped or let go again |
| [payout-authority-cutover.md](payout-authority-cutover.md) | An environment is upgraded from a release before 0.22.0, or payment-service ended with `NOT_HANDED_OVER`, `HANDOVER_NOT_ENDED` or `REFUND_LINE_NOT_TURNED` |
| [wallet-top-ups.md](wallet-top-ups.md#before-the-upgrade-to-0220) | An environment is upgraded from a release before 0.22.0, or money-service ended with `OLD_TOP_UPS_NOT_RETIRED` |
| [payout-sender-cutover.md](payout-sender-cutover.md) | Rehearse sender cutover and rollback with payouts stopped |
| [payout-budget-limits.md](payout-budget-limits.md) | Rehearse a request and independent approval for global and merchant limits |
| [payout-control-incarnation.md](payout-control-incarnation.md) | The database of money-service was restored, or payment-service and money-service disagree about the payout control, `PayoutAuthorityWithoutEnforcement` |
| [merchant-reconciliation.md](merchant-reconciliation.md) | The books of a merchant and the ledger disagree, and the merchant is held |
| [payments-against-the-ledger.md](payments-against-the-ledger.md) | A payment differs from its debit in the ledger or a refund from its entry, or the check does not end, `PaymentsDifferFromTheLedger`, `FailedPaymentWasDebited`, `RefundDiffersFromTheLedger`, `PaymentsNotCheckedAgainstTheLedger`, `PaymentLedgerWentBack`, `PaymentLedgerWalkHeldBack`, `PaymentStaysOpen`, `RefundStaysOpen` |
| [revgate.md](revgate.md) | Check revision comparisons with synthetic traces and counter snapshots |
| [refund-controls.md](refund-controls.md) | A refund waits for approval, the limits of the refunds of a merchant change, or payment-service logs `REFUND_SENT_BEFORE_THE_TURN` |
| [ledger-reconciliation.md](ledger-reconciliation.md) | The reconciliation of the ledger does not complete or minutes are not claimed, `LedgerNotReconciled`, `LedgerReconciliationSlotsMissed` |
| [bank-balance-checkpoint.md](bank-balance-checkpoint.md) | The checkpoint of the bank balance is not trusted or its repair does not move, `BankBalanceCheckpointNotTrusted`, `BankBalanceCheckpointReadsDiffer`, `BankBalancePastDaysBehind` |
| [statement-continuity.md](statement-continuity.md) | Compare the opening balance of a saved statement with the previous day's close, and look at an answer of the bank that disagrees with what is kept |
| [money-migrations.md](money-migrations.md) | money-service does not start, its bootstrap or its migration did not end, or its database was restored |
| [entry-not-posted.md](entry-not-posted.md) | An entry of the ledger was not posted, `EntryNotPosted` |
| [payout-obligation-unproven.md](payout-obligation-unproven.md) | A payout has no proved obligation, `PayoutObligationUnproven`, a refund the ledger cannot place, `RefundLineUnproven`, or a refund was recorded on the other side of the payout, `RefundLineAskedOtherwise` |
| [approval-by-amount.md](approval-by-amount.md) | An action on money needs a second person |
| [wallet-top-ups.md](wallet-top-ups.md) | A step or a deadline of a top-up of wallet-service waits or gave up, `OutboxMessageWaits`, `DeadlineOverdue` or `DeadlineFailed` |
