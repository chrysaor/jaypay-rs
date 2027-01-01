# Merchant receivables collection and write-off

[Decision 0254](../decisions/archive/0.23.0/0254-review-merchant-receivables-before-posting.md) covers the isolated exercise for [#425](https://github.com/chrysaor/jaypay-rs/issues/425). Start with the [read-only comparison](../runbooks/merchant-reconciliation.md#check-a-negative-balance). The [bounded checks and counterexamples](receivables/README.md) show why a snapshot cannot authorize a live action.

## Exercise the two actions

The [PostgreSQL tests](../../backend/services/money-service/tests/payment_refunds.rs) provide the only enabled staff router. They construct a separate instance with synthetic receipt evidence. A normal server has neither this route nor a switch to open it. No bank instruction is sent.

The exercise submits `POST /ledger/receivable-requests` with an immutable UUID, merchant number, positive KRW amount, reason and evidence reference. The existing staff approval book records the requester, reviewers and decisions. A repeated request with identical terms returns its approval or posted entry. Reusing the UUID with changed terms fails. A receipt also needs a trusted match on the company account, transaction number, merchant and amount. A replica that lacks this proof leaves the approval retryable.

- `COLLECTION` records a verified incoming receipt once. A partial receipt reduces only the unpaid portion. A prior loss holds further receipts for separate investigation.
- `WRITE_OFF` requires evidence that the requested amount cannot be recovered. It reduces the balance available for later offsets. It cannot restore a debt or authorize a second payment.

For the exercise, outstanding merchant payables in the ledger bound the amount to set aside for offsets. The check rejects missing or inconsistent journal evidence, reserved payables and a change in the snapshot before posting. A lock timeout leaves the approval retryable. The [remaining dependencies](#dependencies-that-keep-writes-off) prevent this from being used as a live eligibility decision.

## Current behavior

A refund after payout debits `MERCHANT_RECEIVABLES` for the merchant's share. Later payouts credit it through offsets. Keep that account and those offsets. The negative balance list includes pending refunds and may reflect offsets the ledger has yet to accept. Use it to find cases for review. Use the ledger and reconciled payout evidence to establish what can be collected.

## Industry practices

Primary sources reviewed on 2026-12-22.

| Practice | Tradeoff and proposed use |
| --- | --- |
| Invoice or merchant transfer | Request payment outside the ledger action. Pilot recording collections after verifying receipt. An invoice can be uncollectible and still recoverable later. [Stripe Invoicing](https://docs.stripe.com/invoicing/overview#uncollectible) |
| Direct debit | It depends on eligible accounts or verified funding instruments. Defer until the bank contract covers authorization, retries and returns. [Stripe Connect](https://docs.stripe.com/connect/account-balances), [Adyen funding](https://docs.adyen.com/marketplaces/top-up-balance-account) |
| Reserve | Fixed and rolling reserves reduce future exposure and delay access to funds. Evaluate separately with refund and payout data. [Stripe reserves](https://docs.stripe.com/connect/connected-account-reserves) |
| Aged debt | Stripe describes a collection transfer after 180 days in its platform liability arrangement. Adyen describes compensation after more than 30 days. For JayPay, use age to escalate for review and require an explicit loss decision. [Stripe Connect](https://docs.stripe.com/connect/account-balances), [Adyen balance verification](https://docs.adyen.com/marketplaces/reconciliation-use-cases/verify-balances/) |

## Eligibility and posting

Calculate residual receivables per merchant and currency from posted refund shares less posted offsets, collections and write-offs. Then subtract reconciled unstarted payouts to find the eligible shortfall. For a KRW 10,000 receivable with KRW 4,000 in eligible payouts, the maximum action is KRW 6,000. Posting that amount leaves KRW 4,000 to offset against later payouts. Hold cases with stale evidence, pending items that affect eligibility, unexplained differences or unsupported currencies.

- **Record collection.** Verify an incoming bank movement and match its identity, merchant, currency and amount. Debit `BANK` and credit `MERCHANT_RECEIVABLES` for a receipt that has yet to be booked. If it was booked to a dedicated clearing account, debit that clearing item instead. Hold excess, disputed, returned and late receipts for review. Posting depends on [#687](https://github.com/chrysaor/jaypay-rs/issues/687) or equivalent trusted evidence.
- **Write off.** Debit a proposed loss account for the merchant, `MERCHANT_WRITE_OFF_EXPENSE`, and credit `MERCHANT_RECEIVABLES`. Preserve the history and use separately approved linked entries for corrections and later recoveries.

A write-off by itself grants no authority to waive or resume collection. Exclude the written-off portion from automatic offsets. If money arrives later, keep the receipt unallocated until a reviewer establishes the right to collect and links the receipt to the original loss, less prior recoveries. Do not reopen the original debt. Confirm the treatment of existing allowances with the accounting owner before posting any expense.

Keep gross refund debt and original offsets in the sales equation. Reconcile residual receivables separately and account for the expense in the global ledger equation. Trace every action to its journal and approval and every collection to its bank movement. Include later action revisions in reconciliation boundaries.

## Approval and retries

Apply the configured [approval tiers and staff-day limits](../runbooks/approval-by-amount.md). Require a reviewer distinct from the requester for both actions at every amount and preserve the stricter administrator tier. Record the authenticated staff identity, reason and opaque evidence reference. Keep bank details out of logs, metrics and events.

Make money-service the sole writer. Claim a stable action ID and compare the command fields on retry. Claim each bank movement once across cases and statement revisions. Take the existing receivables lock shared with payout offsets and lock the payable balance in a consistent order. Recheck the ledger and approved case version under lock. Send changed eligibility back for review. Commit the journal, approval result, audit and outbox together. Perform remote calls outside the transaction.

A timeout leads to lookup or retry under the same ID. A retry after commit returns the recorded result. Payment-service applies events once through its inbox. Advance a merchant revision with each posting. Before accepting a new payout entry (P1), money-service must lock the receivable even for a zero offset and reject a missing or stale quote revision. This closes the window before the event reaches payment-service. A repeat of a recorded payout still returns its original result. Block payout quotes for the affected merchant while results are unknown, the projection is behind or reconciliation fails.

## Dependencies that keep writes off

- The existing [cash classifier](../../backend/services/money-service/src/domain/cash_match/expected.rs) does not identify an incoming receivables collection. The evidence key in [cash allocation](../../backend/services/money-service/migrations/0067_cash_allocation.sql) is the company account, currency and bank transaction number. A statement revision cannot give the same movement a second use. Require one exclusive allocation across all consumers before opening collection. A read-only receipt comparison remains possible.
- The [current payout check](../../backend/services/money-service/src/application.rs) tests a positive offset against the receivable. Require a current revision even for zero. A revision must cover changes to eligible payables as well as the receivable. If the two services cannot establish a common boundary, defer posting. A maximum payment id alone misses later changes.
- Acquire the payout control lock first, then the merchant receivable and payable locks in the order used by payout entry. Advance both the control and merchant revisions at commit. Keep old results available on retry. Ensure general ledger adjustments and previously approved but unexecuted adjustments cannot bypass the dedicated action.
- Use the seven-day alert for triage only. The date of the first negative observation can change independently of posted debt. Base a proposed loss on dated recovery evidence and the specific amount no longer expected to be recovered.

## Validation and rollout

1. Demonstrate both actions against isolated PostgreSQL and the service boundaries. Race two replicas using the same action, different actions against one receipt, concurrent approvals, and payout offsets against collection. Test conflicting IDs, stale approvals, crashes, lost replies, duplicate delivery, a stale zero-offset quote before event delivery and late recovery. Require balanced entries, one economic effect per action, zero unapproved postings and zero collections based on pending refund amounts.
2. Compare with cases that currently wait for new sales. Measure resolved and unresolved amounts, oldest pending case, projection delay, reconciliation differences, lock waits and payout latency. Establish a baseline before setting operating thresholds.
3. Add compatible readers and tables first. Exercise mixed versions and keep postings disabled until all readers can reconcile the new entries. On rollback, stop accepting new actions and keep readers and retries working for committed actions. If receipt identity or collection uniqueness cannot be verified, retain the read-only comparison.

Before live use, confirm the accounting treatment, collection rights and bank evidence with the owner. Prove that a late receipt cannot be applied twice. Keep [gap 15](../flow-states.md#gaps) open until both actions and their replay checks pass.
