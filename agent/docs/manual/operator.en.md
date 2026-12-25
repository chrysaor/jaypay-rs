# Operator manual

## operator-access | Why does Settlement show `Not open to you`?

Sign in with your staff account. Settlement checks both the role and group for each view. `Merchant reconciliation` and `Refunds` require at least settlement operator in finance, merchant operations or risk. `Webhook deliveries` requires at least settlement operator in merchant operations. Most action controls require settlement manager. Ask the staff access owner to check the assigned role and group. For an HTTP 403 `FORBIDDEN`, check the required role and token audience before retrying.

Source · [views.ts](../../../frontend/apps/settlement/src/views.ts) · [permissions.ts](../../../frontend/apps/settlement/src/permissions.ts) · [errors.md](../../../docs/errors.md)

## operator-members | How do I look up a customer in Admin?

Open `Members`, enter a name or member ID in `Name or member ID` and choose `Search`. Open the matching member to view the wallet, bank account and history. Verify the member ID before using the record for support or taking an action. In Admin, Admin and Operator may edit members, while Viewer has read access.

Source · [Members.tsx](../../../frontend/apps/admin/src/screens/Members.tsx) · [permissions.ts](../../../frontend/apps/admin/src/permissions.ts)

## operator-wallet-unknown | What should I do about `refundSafety UNKNOWN` or `REFUND_NOT_SETTLED`?

Read the top-up by request ID and check the bank and ledger evidence. Admin `Reviews` → `Top-ups` shows the money-service queue from `GET /money/reviews`. The wallet-service runbook uses `GET /wallet/reviews/{requestId}` for wallet-owned top-ups. When `refundSafety` is `UNKNOWN`, use `Ask the bank again` on the matching Admin record or the wallet runbook's inquiry route for a wallet-owned top-up. Leave both resolutions on hold until the bank gives a final result. HTTP 409 `REFUND_NOT_SETTLED` leaves the state unchanged.

Source · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [Reviews.tsx](../../../frontend/apps/admin/src/screens/Reviews.tsx) · [review.ts](../../../frontend/apps/admin/src/api/review.ts) · [errors.md](../../../docs/errors.md)

## operator-wallet-conflict | How do I handle `REFUND_EVIDENCE_CONFLICTS`?

The bank reported that the same top-up refund finished and that it was refused. The wallet detail can show `refundSafety CONFLICT`, and the current money-service record can show `The bank said that the refund finished and that it was refused`. Keep the review open. Preserve the recorded evidence, compare the bank answers with the ledger, and escalate through the incident procedure. The conflict has no force-resolution endpoint.

Source · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-wallet-pending | What does `REVIEW_ACTION_NOT_FINISHED` block?

Another action on the same top-up has not finished. Read the current review and identify the action already in progress. For a wallet-service review whose action lease has expired, use the recorded action and the same outcome if it was a resolution. Follow the runbook for actions backed by approval, which its worker retries. Preserve the pending record so the original action can finish safely.

Source · [wallet-top-ups.md](../../../docs/runbooks/wallet-top-ups.md) · [errors.md](../../../docs/errors.md)

## operator-refunds | Where do I check a refund waiting for approval or a wallet?

Open Settlement → `Refunds`. The list reads `GET /settlement/refunds` by status. `Waiting for the ledger` maps to `REQUESTED`. `The payer has no wallet to receive it` maps to `NO_WALLET_TO_RECEIVE`. For either state, the action panel can offer `Ask the ledger again` or `Close without a refund`. The missing-wallet case requires a reference. `Over the limit of a day of the merchant` is `AWAITING_APPROVAL`, with refund approval or refusal actions. Check your permissions and the evidence before deciding.

Source · [Refunds.tsx](../../../frontend/apps/settlement/src/screens/Refunds.tsx) · [refund.ts](../../../frontend/apps/settlement/src/api/refund.ts)

## operator-payouts | What does `The bank still has not answered.` mean on a payout?

Open `Payouts` and read the payout, payment and `Payment status` together. The message is displayed for `UNCONFIRMED`. Where permitted, `Ask the bank again` sends an inquiry through `POST /settlement/payouts/{payoutId}/ask-again`. Treat the payout as uncertain until the bank evidence settles it. Check the action offered for the current state before considering a new attempt. When a payout was closed without a bank answer, a new attempt waits until the bank confirms it did not pay.

Source · [Payouts.tsx](../../../frontend/apps/settlement/src/screens/Payouts.tsx) · [payout.ts](../../../frontend/apps/settlement/src/api/payout.ts)

## operator-reconciliation | Why is a payment marked `MERCHANT_NOT_RECONCILED`?

Open Settlement → `Merchant reconciliation`. The page reads `GET /settlement/merchant-reconciliation`. Compare `Equation`, `Expected`, `Found`, `In flight` and `Holds payouts` for the merchant. An open merchant mismatch holds its payouts. A fee mismatch without a merchant holds none. If an authorized manager chooses `Reconcile again` with evidence, the server compares records again. A read failure `LEDGER_NOT_READ` means no new comparison was completed.

Source · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md)

## operator-schedule | Who can change the `Reconciliation schedule`?

A finance settlement viewer or higher can open the schedule and read `Every`, `Last reconciled`, `Next by` and `Changes of the schedule`. A finance settlement manager can submit a change with evidence. Set a whole number of seconds from 60 to 86400. HTTP 400 `RECONCILE_EVERY_OUT_OF_RANGE` calls for a corrected interval. HTTP 409 `RECONCILE_EVERY_UNCHANGED` means the interval is already in effect.

Source · [ReconciliationSchedule.tsx](../../../frontend/apps/settlement/src/screens/ReconciliationSchedule.tsx) · [merchant-reconciliation.md](../../../docs/runbooks/merchant-reconciliation.md) · [errors.md](../../../docs/errors.md)

## operator-payout-stop | How do I read a payout stop when the control cannot be read?

Open Settlement → `Payout stop` and check the current control and scope of each open block. The site can show `The payout control was not read, so this block cannot be lifted yet.` After `PAYOUT_CONTROL_NOT_READ`, read the current control again before deciding. For a stale lift, use the refreshed control and follow the runbook. A staff block and a ledger block have different lifting requirements.

Source · [payout-stop.md](../../../docs/runbooks/payout-stop.md) · [PayoutStop.tsx](../../../frontend/apps/settlement/src/screens/PayoutStop.tsx) · [errors.md](../../../docs/errors.md)

## operator-approvals | Why is `Cancel the request` the only approval action shown for me?

In Settlement → `Approvals`, a requester with action access sees `Cancel the request` for their own request. Another eligible staff member can see `Approve` and `Refuse`. A request requiring `SECOND_PERSON_AND_ADMIN` also shows `Approve as admin` to a staff member with action access. Read `Needs`, `Status` and `Approved by`, and submit the reason when recording a decision. Check the approval and underlying transaction status after the decision.

Source · [Approvals.tsx](../../../frontend/apps/settlement/src/screens/Approvals.tsx) · [approval-by-amount.md](../../../docs/runbooks/approval-by-amount.md)

## operator-webhooks | How do I check a failed webhook delivery?

Open Settlement → `Webhook deliveries`. Check `Merchant`, `Endpoint`, `Attempts`, `Last answer` and `Failed at`. With the required role and a recorded reason, use `Send again` for the existing delivery after checking the endpoint with the merchant. It calls `POST /settlement/webhook-deliveries/{deliveryId}/resend`. A delivery retry concerns notification. Verify payment status in the payment record.

Source · [WebhookDeliveries.tsx](../../../frontend/apps/settlement/src/screens/WebhookDeliveries.tsx) · [webhook.ts](../../../frontend/apps/settlement/src/api/webhook.ts)
