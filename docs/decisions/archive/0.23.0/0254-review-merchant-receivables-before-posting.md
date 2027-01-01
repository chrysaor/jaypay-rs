# 0254. Review merchant receivables before posting

## Release

0.23.0

## Status

accepted

## Context

A refund after payout creates a receivable. A new sale can cover it before an operator acts. Both a bank receipt and a loss decision may arrive twice. The negative balance list includes work that the ledger has yet to accept.

## Options

The [comparison of payment services](../../../models/merchant-receivables.md#industry-practices) covers invoice collection, bank debits and reserves. Pulling money or retaining a reserve requires a separate mandate. A generic adjustment lacks receipt identity and could race a payout.

## Decision

Rehearse recording a confirmed receipt and writing off an evidenced loss. Use the existing approval book and a second person even for a small amount. Retain the administrator tier. The seven-day alert starts a review. It never authorizes a loss.

The staff request and approval share a transaction. Compare the request identity, terms, requester, reason and evidence on retry. Recheck the control incarnation, revision, append-only merchant line count, receivable and payable at execution. A changed snapshot needs fresh review. Lock payout control before merchant receivables and payables. A posted action, ledger entry, outbox fact, control advance and approval result commit together. Replay an existing result before checking today's eligibility.

For the KRW exercise, a bank movement belongs to one posting by company account and transaction number across all merchants. After a loss, hold subsequent receipts for separate review. Write-offs and collections reduce the residual once. Both accounts are closed to new general adjustments.

## Validation

The [PostgreSQL cases](../../../../backend/services/money-service/tests/payment_refunds.rs) start with 9,700 in receivables. A 970 receipt leaves 8,730. A full write-off leaves zero. Concurrent approvals on the same balance cannot both post. Failing the posting insert rolls back the journal. The [models](../../../models/receivables/README.md) also exercise a stale zero-offset payout and a competing receipt consumer.

## What we gave up

Only an isolated test router accepts these requests. Verified receipts there are synthetic and local to the exercise. A normal server has no activation switch or gateway route. The general adjustment restriction applies to new requests and unexecuted approvals even while the exercise is off. Keep historical replay and the read-only reports available.

## When to decide again

Before any activation, require one exclusive bank allocation across consumers, reconciled payment snapshots, a payout revision check even for zero offsets, and readers that include both actions. Prove mixed-version recovery and drain incompatible writers. For rollback stop admission first and retain readers for committed actions. No real receipt or loss may be posted by this exercise.

## Links

- [#425](https://github.com/chrysaor/jaypay-rs/issues/425)
- [Check a negative balance](../../../runbooks/merchant-reconciliation.md#check-a-negative-balance)
