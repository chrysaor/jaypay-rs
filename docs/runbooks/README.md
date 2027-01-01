# Runbooks

Start with the [alert catalog](../alerts.md) for severity and routing. Search this page for an alert name or error code.

## Investigate a transaction

| Symptom | Runbook |
| --- | --- |
| A top-up stalls or needs review | [Wallet top-ups](wallet-top-ups.md) · `OutboxMessageWaits`, `DeadlineOverdue`, `DeadlineFailed` |
| A payment, payout or refund differs from the ledger | [Compare entries](payments-against-the-ledger.md) · `PaymentsDifferFromTheLedger`, `FailedPaymentWasDebited`, `RefundDiffersFromTheLedger` |
| A remittance differs from the ledger or its check stalls | [Remittances against the ledger](remittances-against-the-ledger.md) · `RemittancesDifferFromTheLedger`, `RemittancesNotCheckedAgainstTheLedger` |
| A check must rest during work on the ledger, or run now | [Pause, resume or run a check](scheduled-jobs.md) · `JOB_PAUSED`, `JOB_RUNNING`, `JOB_NOT_PAUSED`, `PAUSE_TOO_LONG` |
| A check stalls or a transaction stays open | [Check progress](payments-against-the-ledger.md) · `PaymentsNotCheckedAgainstTheLedger`, `PaymentLedgerWentBack`, `PaymentLedgerWalkHeldBack`, `PaymentStaysOpen`, `RefundStaysOpen` |
| A merchant is on hold | [Merchant reconciliation](merchant-reconciliation.md) |
| A payout has no proof or a refund is out of order | [Payout evidence](payout-obligation-unproven.md) · `PayoutObligationUnproven`, `RefundLineUnproven`, `RefundLineAskedOtherwise` |
| A refund needs approval or exceeds a limit | [Refund controls](refund-controls.md) · `REFUND_SENT_BEFORE_THE_TURN` |

## Check the books

- [Missing entry](entry-not-posted.md) · `EntryNotPosted`
- [Incomplete ledger reconciliation](ledger-reconciliation.md) · `LedgerNotReconciled`, `LedgerReconciliationSlotsMissed`
- [Untrusted checkpoint or stalled repair](bank-balance-checkpoint.md) · `BankBalanceCheckpointNotTrusted`, `BankBalanceCheckpointReadsDiffer`, `BankBalancePastDaysBehind`
- [Compare consecutive statements and conflicting bank replies](statement-continuity.md)

## Control payouts

- [Stop or resume payouts](payout-stop.md) · [Investigate unfinished settlement](settlement.md) · [Check approval thresholds](approval-by-amount.md)
- [Check authority after a restore](payout-control-incarnation.md) · `PayoutAuthorityWithoutEnforcement`
- [List the holidays of the banks](bank-holidays.md) once a year, before October
- Roll out, stop or restore [the payouts by batch](payouts-by-batch.md), read why a merchant waits and end a held batch.
- Change [the limits of the payouts](payout-budget-limits.md) as two people.

## Release, upgrade or restore

- [Verify or restore environment-specific observability](observability-isolation.md)

- [Check the members of before 0.23.0 against the bank](members-of-before.md), once for an environment and after everything else of the upgrade
- [Release branches and fixes](release-flow.md) · [Bootstrap, migrate or restore money-service](money-migrations.md)
- Upgrading from 0.22.0? End [the old payouts](old-payouts-before-0-23-0.md) with 0.22.0 and start 0.23.0 first. payment-service 0.24.0 ends with `NOT_UPGRADED_THROUGH_0_23_0` on a database 0.23.0 did not finish, and its migration `0085` raises `OLD_PAYOUTS_NOT_ENDED` on [old work that is left](old-payouts-before-0-23-0.md#the-upgrade-to-0240).
- Upgrading from before 0.22.0? Check [top-up retirement](wallet-top-ups.md#before-the-upgrade-to-0220) for `OLD_TOP_UPS_NOT_RETIRED` and [payout handover](payout-authority-cutover.md) for `NOT_HANDED_OVER`, `HANDOVER_NOT_ENDED` or `REFUND_LINE_NOT_TURNED`.
- [Check 28-day payment budgets](payment-budget.md) · [Rehearse a Dev rollout](rollout-dev.md) · [Compare revisions with synthetic traces](revgate.md)
