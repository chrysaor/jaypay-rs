# Approval of an action on money

Decision [0077](../decisions/archive/0051-0100/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md). An action of staff that moves money without an answer of the bank needs the reference of the evidence at every amount, and more people above an amount. The rules are pure functions of `jaypay_common::approval`, and each service keeps its own requests in `approval_request` and `approval_decision` through `jaypay_common::approval_book`.

| Service | Route | Action | Amount | Why it is a target |
| --- | --- | --- | --- | --- |
| remittance-service | `POST /remittance/reviews/{remittanceId}/close-as-paid` | `CLOSE_AS_PAID` | the remittance | Completes the remittance and confirms the transfer in the ledger without the bank |
| remittance-service | `POST /remittance/reviews/{remittanceId}/close-as-not-paid` | `CLOSE_AS_NOT_PAID` | the remittance | Refunds the sender when the bank does not answer the cancel. A cancel the bank confirms ends the request as carried out with `BANK_VOIDED` |
| remittance-service | `POST /remittance/reviews/{remittanceId}/refund` | `REFUND` | the remittance | Included as unclear: it refunds only after the bank or the void says so, but a person starts it |
| payment-service | `POST /settlement/payouts/{payoutId}/close-as-paid` | `CLOSE_AS_PAID` | the payout | Records the payout as paid without the bank |
| payment-service | `POST /settlement/payouts/{payoutId}/close-as-not-paid` | `CLOSE_AS_NOT_PAID` | the payout | Closes the payout without the bank, so its payments are paid out again |
| money-service | `POST /money/reviews/{requestId}/resolve` | `RESOLVE_RECHARGE_REVIEW` | the top-up | Included as unclear: `CHARGED` credits the wallet and `REFUNDED` ends the top-up, both on a person's word about the bank |
| wallet-service | `POST /wallet/reviews/{requestId}/resolve` | `RESOLVE` | the top-up | The same resolution for a top-up wallet-service runs. The requests are listed and decided under `/wallet/approvals`, and kept in `approval_request` of the database `wallet` |
| money-service | `POST /ledger/adjustment-requests` | `LEDGER_ADJUSTMENT` | the sum of the debits | Changes the ledger with no bank behind it, decided once for each `requestId` |
| money-service | `POST /ledger/adjustments` | `LEDGER_ADJUSTMENT` | the sum of the debits | Changes the ledger with no bank behind it |

Not targets, because the bank answered or no money moves: retry and ask-again, which ask the bank, `confirm-bank-mismatch`, `acknowledge-refunded-but-paid`, `acknowledge` and `acknowledge-closed-but-paid`, which record what a person checked, `close-refused-refund`, which asks the ledger and moves no money, `new-attempt`, which sends to the bank, and `settle-again`, which the ledger checks.

- Up to `APPROVAL_SECOND_PERSON_ABOVE` the action runs at once, `needed` `ALONE`. Above it a second person approves, `SECOND_PERSON`, and above `APPROVAL_ADMIN_ABOVE` two people other than the one who asked approve and one of them as admin through `approve-as-admin`, `SECOND_PERSON_AND_ADMIN`. The owner set 100000, 1000000 and 1000000.
- Before an action runs alone, it is counted toward the total of the staff member for the day in `staff_alone_action` of money-service, which serves all four services through `POST /ledger/staff-alone-actions`. Once the total before it is above `APPROVAL_ALONE_DAILY_LIMIT`, the action waits for a second person at any amount, with `why` `ALONE_LIMIT_REACHED`. When money-service does not answer, it waits too, with `why` `ALONE_BOOK_UNANSWERED`.
- A waiting answer is 202 with the request: `approvalId`, `action`, `subject`, `amount`, `needed`, `why`, `requestedBy`, the reason, `status`, `outcome`, `requestedAt` and `decisions`. A second action on the same subject while a request is `WAITING` or `APPROVED` answers 409 `APPROVAL_ALREADY_OPEN`.
- `GET {prefix}/approvals` lists the `WAITING` and `APPROVED` requests, or those of `?status=`. `approve`, `approve-as-admin` and `refuse` answer 403 `APPROVAL_OF_OWN_REQUEST` to the one who asked, `approve` and `approve-as-admin` 409 `ALREADY_APPROVED` to a person who already approved, `cancel` 403 `CANCEL_BY_ANOTHER` to anyone else, and all 409 `APPROVAL_NOT_WAITING` once the request ended.
- The last approval runs the action at once, and the sweep every 30 seconds runs an `APPROVED` request again until it ran, expires a `WAITING` one after `APPROVAL_WAITS_AT_MOST_SECONDS` and ends one whose subject left the review as `OVERTAKEN`. The action writes its row with the id of the approval and marks the request `CARRIED_OUT` in its own transaction, so it runs once.
- A remittance closed as not paid without an answer of the bank refunds the sender from `PAID_AHEAD_OF_BANK` and opens a `bank_claim`. The reconciliation answers `paidAheadOfBank`, `bankClaims` and `bankClaimsDifference`, and the gauges `jaypay_ledger_paid_ahead_of_bank` and `jaypay_ledger_bank_claims_difference` show them.
- The gauges `jaypay_approval_requests{status}` and `jaypay_approval_oldest_age_seconds{status}` drive `ApprovalWaitsLong` and `ApprovalNotCarriedOut`. The admin console lists and decides the requests on the Approvals page.

The approval of a refund of a payment over the limit of its merchant, decision [0073](../decisions/archive/0051-0100/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md), stays apart, see decision [0077](../decisions/archive/0051-0100/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md).

## An adjustment request that does not agree

`AdjustmentRequestInconsistent` fires for 30 minutes when `jaypay_adjustment_requests_inconsistent` of any instance counts more than any instance counted in the day before, and at once when it counts above 0 with no count in that day, that is when one more row is counted of `ledger_adjustment_request` whose approval and adjustment do not agree, for example a request recorded alone without its adjustment, an approval carried out without one, or an adjustment that names another request. A copy of such a request answers 503 `ADJUSTMENT_REQUEST_INCONSISTENT` and posts nothing, and its approval is not carried out. The gauge is counted at each recount of the reconciliation runs. `AdjustmentRequestRefusedAsInconsistent` fires when a copy or the carry of an approval was refused for that reason, including a request refused before it had a row because a key of its namespace, `adjustment:req:<requestId>` or `money:adjustment:req:<requestId>`, is held by another row. The error log of money-service names the `request_id` and why, and the steps below hold for both.

1. List the requests with what the ledger keeps of them:

   ```sql
   SELECT request.request_id, request.path, request.staff, request.amount, request.asked_at,
          approval.approval_id, approval.status, mine.adjustment_id AS by_request, theirs.adjustment_id AS by_approval
   FROM ledger_adjustment_request request
   LEFT JOIN approval_request approval ON approval.approval_id = request.approval_id
   LEFT JOIN ledger_adjustment mine ON mine.request_id = request.request_id
   LEFT JOIN ledger_adjustment theirs ON theirs.approval_id = request.approval_id
   ORDER BY request.asked_at DESC;
   ```

2. For each request that does not agree, read the entry of the adjustment in `ledger_entry` and `ledger_line`, the decisions in `approval_decision`, and the logs of money-service with `request_id`.
3. Decide with the staff member who asked whether the money moved as the request asked. A row of these tables is never changed or deleted. Correct the ledger with a new adjustment under a new `requestId`, and name the request in its `incident` and `reference`.
4. The gauge keeps counting the request after the correction, because its row stays, and the alert fires again only for a new one. Record the request and the correction in the incident, so the count that stays is explained.

