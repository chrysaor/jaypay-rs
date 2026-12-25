# A bank charge with no matching top-up

New charges follow [decision 0250](../decisions/0250-claim-a-top-up-before-charging-the-bank.md). The [models](top-up-claim/README.md) check admission and cutover. The settlement options below concern historical funds.

Proposal for [#706](https://github.com/chrysaor/jaypay-rs/issues/706). No action, journal account or authority below is approved. The [wallet runbook](../runbooks/wallet-top-ups.md#a-charge-moved-and-the-ledger-keeps-the-top-up-for-nobody) remains in force. Follow [0169](../decisions/archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md) for ordinary reviews.

## Which amount needs an owner

Suppose the ledger accepted a request for KRW 10,000 from money-service. The bank instead moved KRW 7,000 for wallet-service under the same charge key. The bank rejected the other charge and the ledger refused the wallet step. If neither service credited, held or returned the KRW 7,000, the entire KRW 7,000 needs an explanation. The KRW 3,000 difference has no role in settlement. Never infer the payer from the request that won on the ledger.

## First establish the facts

Separate the historical inventory from live incident handling. Start with a read-only inventory per environment. Use restricted snapshots and independent bank statements with a recorded cutoff and complete coverage. Preserve evidence references and revisions. Store the three answers, member and amount together in an access-controlled case record. Use only an opaque reference in an ordinary ticket. Keep member, account and statement details out of logs and metrics. A live wallet review can invoke a bank inquiry that advances a pending transfer. Use stored evidence for the inventory.

1. Check the route, every writer and rollback image, the persisted closure of `top_up_admission` and the version 2 drain. Follow the [retirement checks](../runbooks/wallet-top-ups.md#retiring-the-old-top-ups), including the row of `top_up_retirement` and the same `retirement_id` in the wallet certification. Repeat after a restore. A flag alone cannot prove closure.
2. Read all pages of the wallet review list through `nextAfter` and check `total`. Check the full population, including every ledger refusal, missing or failed owner check, both services' reviews, pending work, previous manual actions, credits, holds, releases and refunds. Work in both directions from the bank statement and the applications. Include same-amount requests with different accounts. A zero alert count and a drained legacy service leave historical cases to verify.
3. Match the original movement to its bank identity, payer, source, company destination, amount, currency and direction. Match returns to that movement, including returns outside JayPay. Require complete history through the cutoff and independent confirmation of finality. Keep contradictory, stale, partial or missing evidence open.

| Evidence | Proposed disposition |
| --- | --- |
| Proven absence of a charge | Record the evidence and reconcile the application state. No return. |
| Unknown movement, or a pending charge or return | Investigate. No new instruction. |
| Proven credit or ordinary hold | Refer to its current owner. Block a second posting. |
| Exact return already confirmed | Reconcile both legs and journal history. Never send again. |
| Unmatched final receipt with all other paths excluded | Present for separate approval. No automatic wallet credit. |

## Choice for the owner

Retain the existing incident process if every environment proves the overlap closed and all historical movements reconcile. Preserve the evidence and alert on recurrence. If the overlap can recur, close the admission gap before adding a settlement path. A direct refund has fewer steps but leaves the receipt unexplained on the ledger while the bank answer is unknown.

If unmatched funds remain, prefer a separate liability followed by a return to the original source. Ask the accounting owner to approve the account, posting dates and treatment of past periods first. Under this option money-service owns one case per original bank movement and all journal entries. Wallet-service refers evidence. Banking-service alone dispatches a return. Keep the existing request owner and ordinary `RECHARGE_SUSPENSE` reviews unchanged.

## Conditions for a future action

- Use a dedicated staff action and history. Authenticate the proposer and a distinct approver. Bind both to the movement, terms, evidence revision, reason and expiry. Any change invalidates approval. Record every transition with actor, time and restricted evidence reference.
- Collect remote evidence outside database transactions. Before posting, block competing credits, holds, refunds and manual returns at their respective writers, including old workers. Require durable acknowledgements and recheck versions under lock. If any writer cannot enforce the exclusion, stop. A second lookup alone cannot prevent a late credit.
- In one money-service transaction claim the unique movement, debit `BANK` and credit the proposed liability for the full receipt, and save the journal reference, audit and outbox intent. Use separate journal identities for receipt and return. Repeating identical terms returns the existing case. Reject changed terms or a second case for the same movement, including a revised statement line.
- At banking-service reserve the return identity across all senders before dispatch. Check `recharge-<requestId>-refund` and any prior return against the exact inverse of the original charge, including purpose and original movement link. Reject ambiguous or conflicting identities. Never invent a replacement key.
- An outbox event only requests a check. Serialize revocation, statement corrections and the one-time send decision at one durable authority. Require current evidence and writer acknowledgements, a matching case revision and unexpired approvals at that decision. If any are stale before authorization, keep the liability open and require fresh approval on the same unsent case. Refuse dispatch if the authority cannot enforce this ordering.
- Consume the permission and mark the return as possibly sent in one commit before network I/O. Only the winning worker may send. Treat corrections after that boundary as exceptions for reconciliation. Duplicate deliveries and restarts can only inquire, even after a crash before the call. A timeout, lost reply or crash after dispatch leaves the result unknown. Recover by inquiry and reconciliation only.
- On independent proof of the exact return, debit the liability and credit `BANK` once in the same transaction as the close record and audit. A refusal, cancellation or generic completion flag alone cannot prove a return. Keep the liability open on uncertainty. Reopen investigation on a statement correction without rewriting history or resending.
- Reconcile both journal legs against bank lines, balance checkpoints and the ledger totals. Preserve ordinary wallet transaction classification. Show open count, amount by currency and oldest age. Link the owner check to a reconciled resolution before clearing its alert. Never clear an alert just because a case exists.

## Release evidence

Apply [large change validation](../architecture/README.md#how-a-large-change-is-validated) before implementation reaches users. Deploy compatible readers and reconciliation support before enabling any new writes. Verify that the previous release can run on the upgraded schema. Block rollback to a writer that bypasses the exclusions. Demonstrate the example above with isolated services and PostgreSQL. Check more than 200 cases and both orders of arrival. Race two replicas, same and changed terms, a late credit, prior return, expired approval and duplicate delivery. Stop before and after each commit and bank send. Restore an older snapshot and fence senders until statements and case histories agree.

Require zero duplicate returns, unintended wallet credits and unbalanced journals. Trace every final movement to one disposition, with unresolved amounts still visible. Compare time to resolution and outstanding exposure with the incident process. If proof fails, disable new dispatch, preserve inquiry and reconciliation, and retain the incident process. The owner decides whether to release.

## External references

Reviewed on 2026-12-22. [Stripe refunds](https://docs.stripe.com/refunds) illustrate returning funds to the original payment method. [Adyen idempotency](https://docs.adyen.com/development-resources/api-idempotency/) describes retry guarantees under its own contract. Verify the actual bank contract before relying on any such guarantee. [OWASP transaction authorization](https://cheatsheetseries.owasp.org/cheatsheets/Transaction_Authorization_Cheat_Sheet.html) describes invalidating authorization when transaction data changes.
