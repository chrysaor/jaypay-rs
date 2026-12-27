# Change records

Every HTTP route that changes data, by service, and where the change is kept. A route is either **Recorded**, because it changes a member, an API key or a bank account and writes a row that names who made the change, or **Exempt**, with the reason. Decision [0069](decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) says why.

`scripts/verify/test_change_records.py` reads every `.route(` of `backend/services/*/src/adapter/web.rs` and fails when a POST, PUT, PATCH or DELETE route is missing from this table, when a row names a route that no longer exists, when an Exempt row gives no reason, or when a Recorded route is missing from the `RECORDED` list of its service's `tests/change_records.rs`, which sends a request to each route in that list and checks that a row was written.

An export of the settlement site changes no data and is a `GET`, so it is not a row of the table. It is recorded all the same: payment-service writes who exported which list with which filter, how many rows and when to `settlement_export` before it sends the file, a refused export too, and `GET /settlement/exports` reads the rows.

## Who made a change

| `changed_by` | When | `staff` | `reason_code` and `reason` | `service` |
| --- | --- | --- | --- | --- |
| `STAFF` | The request carries `X-JayPay-Staff`, which the admin console gateway sets from the signed-in staff member | The staff member's name | Required. The request is refused with 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN` without them, and with 403 `STAFF_NOT_NAMED` when the name is blank | Empty |
| `MEMBER` | The request comes through the customer site, which sets `X-JayPay-Customer-Site` and the member's own `X-JayPay-Member-Id` | Empty | Empty | Empty |
| `SYSTEM` | A request from inside the network that names no person, or a change JayPay makes on its own | Empty | Required, a fixed code such as `INSIDE_THE_NETWORK` or `SIGN_UP_UNDONE` | Required. The calling service from `X-JayPay-Service`, or the service itself for a change it makes on its own. A request from inside the network that names no service is refused with 403 `SERVICE_NOT_NAMED` and stores nothing |

The HTTP client of `jaypay_common` sends the name of its service, the one the service gives to observability, in `X-JayPay-Service` on every call. `scripts/stack/smoke.sh`, `scripts/stack/seed.py` and traffic-generator, which do not use that client, send `smoke`, `seed` and `traffic-generator`. Both gateways remove `X-JayPay-Service` from what they receive. A database CHECK keeps `service` filled on every `SYSTEM` row and empty on every other row.

A `SYSTEM` row of `membership_change` and `bank_account_change` says in `service_proof`, answered as `serviceProof`, how its name was known: `PROVEN` when the service token of the caller proved it, which every service on Kubernetes requires, `DECLARED` when the caller gave it in `X-JayPay-Service` with nothing to prove it, as on Compose, and `SELF` for a change the service made on its own. A CHECK keeps the column empty on every other row, and a row written by the previous release, which does not know the column, leaves it empty. Decision [0076](decisions/archive/0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md). The admin console shows a `SYSTEM` row as `System (payment-service)`.

A member who reads its own history through the customer site gets every row without the staff member's name, and with the service's name.

## Routes

| Service | Route | Record | Where, or why it is exempt |
| --- | --- | --- | --- |
| membership-service | `POST /memberships` | Recorded | `membership_change`, one row for each field of the new member. A failed account at the sign-in service adds `SIGN_UP_UNDONE` rows. A sign-up that goes on with a `PENDING` member of the same email address writes the fields it changed with the reason code `SIGN_UP_AGAIN`, and `member_account_action` the action `SIGN_UP_AGAIN` |
| membership-service | `PUT /memberships/merchants` | Recorded | `membership_change`, one row for each field that changed. The email is stored sealed like the member's own email |
| membership-service | `PUT /memberships/{id}` | Recorded | `membership_change`, one row for each field that changed |
| membership-service | `POST /memberships/pending-accounts/{id}/check-again` | Exempt | Already recorded in `member_account_action`, one row for each check with the staff member, the reason code, the reason and the reference, which a trigger keeps from change. A member whose account is missing gets the `SIGN_UP_UNDONE` rows of `membership_change` |
| banking-service | `POST /banking/account/register` | Recorded | `bank_account_change`, with the account before and after. No account number is copied into the row |
| banking-service | `POST /banking/info` | Exempt | Reads an account at the bank and changes nothing |
| banking-service | `POST /banking/firmbanking/request` | Exempt | Moves money. `bank_transfer` keeps each transfer, its request id and its state |
| banking-service | `POST /banking/firmbanking/recharge` | Exempt | Moves money. `bank_transfer` keeps each transfer, its request id and its state |
| banking-service | `POST /banking/firmbanking/recharge/rollback` | Exempt | Moves money back. `bank_transfer` keeps each transfer, its request id and its state |
| banking-service | `POST /banking/firmbanking/void` | Recorded | `bank_transfer_closing`, action `VOID`, in the transaction that cancels the transfer. It names the staff member and the reason when a person asks, and as `SYSTEM` only the service otherwise, with whether the service was proven. A repeated void writes no row |
| banking-service | `POST /banking/firmbanking/close-as-not-paid` | Recorded | `bank_transfer_closing`, action `CLOSE_AS_NOT_PAID`, in the transaction that sets `closed_as_not_paid_at`, with the staff member, the reason, the service and whether the service was proven. Without a staff member it is refused. A repeated close writes no row |
| banking-service | `POST /banking/firmbanking/inquire` | Exempt | Stores what the bank answered about a transfer. `bank_transfer` keeps the answer with `inquired_at` and `inquiry_answer` |
| banking-service | `POST /banking/statement-reconciliation/differences/{differenceId}/investigate` | Recorded | `bank_statement_difference_change`, action `INVESTIGATE`, in the transaction that moves the difference, with the staff member and the reason. Without a staff member it is refused |
| banking-service | `POST /banking/statement-reconciliation/differences/{differenceId}/resolve` | Recorded | `bank_statement_difference_change`, action `RESOLVE`, in the transaction that resolves the difference, with the staff member, the reason and the evidence in `reference`, which it requires. A change the system makes names the revision of the statement behind it |
| payment-service | `POST /merchants/{merchantId}/api-keys` | Recorded | `merchant_api_key_change`, action `ISSUED`. The key and its hash are never copied into the row |
| payment-service | `DELETE /merchants/{merchantId}/api-keys/{keyId}` | Recorded | `merchant_api_key_change`, action `REVOKED`. Revoking a key that is already revoked writes no row |
| payment-service | `PUT /merchants/{merchantId}` | Exempt | Already recorded in `merchant_term_change` by decision 0066 |
| payment-service | `PUT /merchants/{merchantId}/admission` | Exempt | The row it writes is the record: `merchant_admission` keeps who sent it in `admitted_by`, `MEMBER` or the staff member, and when, and is never changed. The terms it starts are recorded in `merchant_term_change` with the reason code `ENROLLED` |
| payment-service | `POST /payment/request` | Exempt | Moves money. The `payment` row keeps the payment, its request id and its state |
| payment-service | `POST /payment/finish-settlement` | Exempt | Settles only a payment whose last `payout` attempt moved money at the bank, so the `payout` row of that attempt keeps the payout and the `payment` row its settlement. It sends nothing and names no person, and refuses any other payment with 409 `PAYOUT_NOT_PAID` |
| payment-service | `POST /payment/reviews/{paymentId}/retry` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /payment/reviews/{paymentId}/close` | Exempt | Already recorded in `review_action` with the staff member, the reason and what money-service answered for the debit |
| payment-service | `POST /payment/ledger-findings/{findingId}/accept` | Exempt | Moves no money. Already recorded in `payment_ledger_finding_action` with the staff member, the reason, the reference and what both sides showed, and the rows are only added |
| payment-service | `POST /payment/ledger-findings/{findingId}/withdraw` | Exempt | Moves no money. Already recorded in `payment_ledger_finding_action` with the staff member, the reason and the reference, and the rows are only added |
| payment-service | `POST /checkout/sessions` | Exempt | Opens a checkout for a payment. `checkout_session` keeps it |
| payment-service | `POST /payment/checkout/{sessionId}/approve` | Exempt | Moves money. `checkout_session` and `payment` keep the approval |
| payment-service | `POST /settlement/payout-stop` | Exempt | Writes nothing here. money-service records it as `POST /ledger/payout-blocks` below, with the staff member, the reason code, the reason and the reference |
| payment-service | `POST /settlement/payout-stop/lift` | Exempt | Writes nothing here. money-service records it as `POST /ledger/payout-blocks/{blockId}/lift` or `/lift-by-reconciliation` below, with the staff member, the reason code, the reason and the reference |
| payment-service | `POST /settlement/payout-authority/adoption` | Exempt | Already recorded in `payout_authority_change` as `INCARNATION_ADOPTED`, with the staff member, the reason code, the reason, the reference, both incarnations and what the control answered. A refusal and the same adoption asked again write nothing |
| payment-service | `POST /settlement/payouts/{payoutId}/ask-again` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/payouts/{payoutId}/new-attempt` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/payouts/{payoutId}/acknowledge` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/payouts/{payoutId}/acknowledge-closed-but-paid` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| payment-service | `POST /settlement/payouts/{payoutId}/close-as-paid` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/payouts/{payoutId}/close-as-not-paid` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/unpaid-payments/{paymentId}/settle-again` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` | Exempt | Already recorded in `review_action` with the staff member, the reason and the outcome of the reconciliation, or `LEDGER_NOT_READ`, and it changes no money and no entry |
| payment-service | `PUT /settlement/merchant-reconciliation/schedule` | Exempt | Already recorded in `merchant_reconciliation_schedule_change` with the staff member, the reason code and the reason |
| payment-service | `POST /payments/{paymentId}/refunds` | Exempt | Moves money. The `refund` row keeps the refund, its `Idempotency-Key`, its reason, the memo or reference of staff and who asked for it, the merchant's key or the staff member |
| payment-service | `POST /settlement/refunds/{refundId}/ask-again` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/refunds/{refundId}/close` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| payment-service | `POST /settlement/refunds/{refundId}/approve` | Exempt | Already recorded in `refund_approval` with `changed_by`, the staff member, the reason code and the reason, in the columns of this page |
| payment-service | `POST /settlement/refunds/{refundId}/refuse` | Exempt | Already recorded in `refund_approval` with `changed_by`, the staff member, the reason code and the reason, in the columns of this page |
| payment-service | `PUT /merchants/{merchantId}/refund-controls` | Exempt | Already recorded in `merchant_refund_control_change` with `changed_by`, the staff member, the reason code and the reason, in the columns of this page |
| payment-service | `POST /merchants/{merchantId}/webhook-endpoints` | Exempt | Already recorded in `webhook_endpoint_change`, action `CREATED`, with `changed_by`, the staff member or the merchant, the reason code and the reason. The signing secret is never copied into the row |
| payment-service | `POST /merchants/{merchantId}/webhook-endpoints/{endpointId}/disable` | Exempt | Already recorded in `webhook_endpoint_change`, action `DISABLED`, as for the registration |
| payment-service | `POST /merchants/{merchantId}/webhook-endpoints/{endpointId}/rotate-signing-secret` | Exempt | Already recorded in `webhook_endpoint_change`, action `SIGNING_SECRET_ROTATED`, as for the registration. Neither secret is copied into the row |
| payment-service | `POST /merchants/{merchantId}/webhook-deliveries/{deliveryId}/resend` | Exempt | Already recorded in `webhook_delivery_action` with `changed_by`, the merchant or the staff member, the reason code and the reason |
| payment-service | `POST /settlement/webhook-deliveries/{deliveryId}/resend` | Exempt | Already recorded in `webhook_delivery_action` with `changed_by`, the staff member, the reason code and the reason |
| money-service | `POST /money/increase` | Exempt | Moves money. `wallet_change` and the ledger keep each change with its request id, and `ledger_command` keeps the service that sent it |
| money-service | `POST /money/decrease` | Exempt | Moves money. `wallet_change` and the ledger keep each change with its request id, and `ledger_command` keeps the service that sent it |
| money-service | `POST /money/refund` | Exempt | Moves money. `wallet_change` and the ledger keep each change with its request id, and `ledger_command` keeps the service that sent it |
| money-service | `POST /money/increase/void` | Exempt | Makes the request id of a credit void. `wallet_change` keeps the void with its request id, and `ledger_command` keeps the service that sent it |
| money-service | `POST /money/decrease/void` | Exempt | Makes the request id of a debit void. `wallet_change` keeps the void with its request id. payment-service records who asked in `review_action`, and payment-service and remittance-service void a debit by themselves after 500 `ENTRY_NOT_POSTABLE`, which their logs keep with the request id |
| money-service | `POST /money/create-member-money` | Exempt | Opens the empty wallet of a member. Nobody chooses a value, and the `wallet` row is the record |
| money-service | `POST /money/member-money` | Exempt | Reads wallets and changes nothing |
| money-service | `POST /ledger/payouts` | Exempt | Moves money. The ledger keeps each payout with its request id |
| money-service | `POST /ledger/payouts/cancellations` | Exempt | The ledger stores the verified cancellation and original reservation revision in `payout_cancellation` |
| money-service | `POST /ledger/payouts/dispatch-grants` | Exempt | The ledger keeps the payout grant and its budget charge in `payout_reservation` with the reserved attempt and control version |
| money-service | `POST /ledger/payouts/evidence-holds` | Exempt | The ledger keeps the verified banking-service hold in `payout_evidence_hold` with the payment, reserved attempt, destination and time |
| money-service | `POST /ledger/payouts/movements` | Exempt | The ledger records the bank transaction and confirmation against the reserved attempt in the same commit |
| money-service | `POST /ledger/payouts/outcome` | Exempt | A read of the ledger proof for one prepared payment changes nothing |
| money-service | `POST /ledger/payouts/returns` | Exempt | The ledger records the return number in `payout_return` and posts the reversal of the confirmed movement in the same commit |
| money-service | `POST /ledger/payouts/confirm` | Exempt | Moves money. The ledger keeps each payout with its request id |
| money-service | `POST /ledger/transfers/confirm` | Exempt | Moves money. The ledger keeps each transfer with its request id |
| money-service | `POST /ledger/refund-decisions` | Exempt | Moves money. The ledger keeps each refund with its request id and the side it decided, and only payment-service calls it |
| money-service | `POST /ledger/refunds/void` | Exempt | Makes a refund void. `ledger_command` keeps the void with the refund and the service. payment-service records in `review_action` who closes the refund, before it asks for the void |
| money-service | `POST /ledger/receivable-requests` | Exempt | Isolated rehearsal only. `merchant_receivable_request` links the action to its requester, evidence and reason in `approval_request`. The decisions are in `approval_decision` and `merchant_receivable_posting` links the approved request to its journal entry. |
| money-service | `POST /ledger/adjustment-requests` | Exempt | Moves money. `ledger_adjustment_request` keeps each request with the staff member, its approval and a digest of its body, `ledger_adjustment` keeps the adjustment with the reason and the reference, and `approval_decision` keeps every decision on it |
| money-service | `POST /ledger/payment-records` | Exempt | Reads the records of the debits of payments and changes nothing |
| money-service | `POST /ledger/refund-records` | Exempt | Reads the records of the refunds of payments and changes nothing |
| money-service | `POST /ledger/remittance-entries-by-id` | Exempt | Reads the entries and the bank claims of remittances by their ids and changes nothing |
| money-service | `POST /ledger/top-up-entries-by-request-id` | Exempt | Reads the entries of top-ups by the ids a walk names them with and changes nothing |
| money-service | `POST /ledger/top-up-records` | Exempt | Reads the records and the entries of top-ups and changes nothing |
| money-service | `POST /ledger/top-ups/{requestId}/claim` | Exempt | wallet-service reserves the requestId before charging the bank. `ledger_top_up_opened` records the service and time, `wallet_change` holds the pending reservation and `ledger_command` records the command. No money moves here. |
| money-service | `POST /ledger/top-ups/{requestId}/credit` | Exempt | A service carries it, not a person. `ledger_top_up_opened` keeps the service that opened the top-up and when, `wallet_change` keeps its state, and the ledger entry of each move is keyed by the requestId |
| money-service | `POST /ledger/top-ups/{requestId}/hold` | Exempt | A service carries it, not a person. `ledger_top_up_opened` keeps the service that opened the top-up and when, `wallet_change` keeps its state, and the ledger entry of each move is keyed by the requestId |
| money-service | `POST /ledger/top-ups/{requestId}/release` | Exempt | A service carries it, not a person. `ledger_top_up_opened` keeps the service that opened the top-up and when, `wallet_change` keeps its state, and the ledger entry of each move is keyed by the requestId |
| money-service | `POST /ledger/top-ups/{requestId}/void` | Exempt | A service carries it, not a person. `ledger_top_up_opened` keeps the service that opened the top-up and when, `wallet_change` keeps its state, and the ledger entry of each move is keyed by the requestId |
| money-service | `POST /ledger/holds` | Exempt | A service opens it, not a person. `ledger_hold` keeps the hold with the service that opened it and when, and `ledger_command` keeps the command with its fingerprint |
| money-service | `POST /ledger/holds/{holdKey}/capture` | Exempt | A service calls it, not a person. `ledger_hold` keeps the service that captured the hold, when and the key of its entry, and `ledger_command` keeps the command with that key |
| money-service | `POST /ledger/holds/{holdKey}/release` | Exempt | A service calls it, not a person. `ledger_hold` keeps the service that ended the hold, when and the reason, and `ledger_command` keeps the command |
| money-service | `POST /ledger/entries-not-posted/{defectId}/close` | Exempt | Moves no money and writes no ledger entry. `entry_not_posted` keeps the staff member who closed the row, the reason code, the reason and the reference |
| money-service | `POST /ledger/payout-blocks` | Exempt | Moves no money and writes no ledger entry. `payout_control_command` keeps each command with its key, the staff member, the reason code, the reason and the reference, and `payout_block_event` keeps what it did to the block |
| money-service | `POST /ledger/payout-blocks/{blockId}/lift` | Exempt | Moves no money and writes no ledger entry. `payout_control_command` keeps each lift with its key, the staff member, the reason code, the reason, the reference and its outcome, also when it was refused, and `payout_block_event` keeps the lift of the block |
| money-service | `POST /ledger/payout-blocks/{blockId}/lift-by-reconciliation` | Exempt | Moves no money and writes no ledger entry. `payout_control_command` keeps each command with its key, the staff member, the reason code, the reason, the reference, the run it read with and its outcome, also when it was refused, and `payout_block_event` keeps the lift of the block |
| money-service | `POST /ledger/open-holds/{holdKey}/release` | Exempt | Moves no money and writes no ledger entry. `ledger_hold` keeps the staff member as `ended_by`, the reason code, the reason and the reference, and `ledger_command` keeps the command with the staff member as its caller |
| money-service | `POST /ledger/wallets/reserved/recount` | Exempt | Moves no money and writes no ledger entry. `wallet_reserved_recount` keeps each recount with the member, the amount before and after, the staff member, the reason and the reference |
| money-service | `POST /ledger/account-balances/recount` | Exempt | Moves no money and writes no ledger entry. `account_balance_recount` keeps each recount with the account, the amount and what the row reserved before and after, the staff member, the reason and the reference |
| money-service | `POST /ledger/clearing/direct-top-ups/{requestId}/settle` | Exempt | Moves money. `ledger_adjustment` keeps the settlement with the staff member, the reason, the reference and the approval it waited for, under the entry `direct-top-up-settlement:<requestId>`, and `approval_decision` keeps every decision on it |
| money-service | `POST /ledger/bank-claims/answer` | Exempt | Moves money. `bank_claim` keeps the answer of the bank on money paid ahead of it, and only remittance-service calls it |
| money-service | `POST /ledger/bank-claims/paid-twice` | Exempt | Moves money. `bank_claim` keeps the claim with its payment and its merchant, and only payment-service calls it, from a run and not for a person |
| money-service | `POST /ledger/bank-claims/recover` | Exempt | Already recorded in `review_action`, action `RECOVER_BANK_CLAIM`, in the transaction that marks the claim, with the staff member, the reason and the reference the calling service passes on. Without a reference it is refused |
| money-service | `POST /ledger/bank-balance/differences/{differenceId}/investigate` | Recorded | `bank_balance_difference_change`, action `INVESTIGATE`, in the transaction that moves the difference, with the staff member and the reason. Without a staff member it is refused |
| money-service | `POST /ledger/bank-balance/differences/{differenceId}/resolve` | Recorded | `bank_balance_difference_change`, action `RESOLVE`, in the transaction that resolves the difference, with the staff member, the reason and the evidence in `reference`, which it requires |
| money-service | `POST /ledger/bank-balance/checkpoints/candidates/{candidateId}/approval` | Exempt | Moves no money and writes no ledger entry. `bank_balance_checkpoint_request` keeps each step with its request id, the staff member, the reason, the revision it was taken on, a digest of its body and its answer, in the transaction of the step, and `bank_balance_checkpoint_replacement` keeps the head replaced, the new root and the staff member |
| money-service | `POST /ledger/bank-balance/integrity-findings/events` | Exempt | Moves no money and writes no ledger entry. `bank_balance_checkpoint_request` keeps each step with its request id, the staff member, the reason, the revision it was taken on, a digest of its body and its answer, in the transaction of the step, and `bank_balance_integrity_event_batch` keeps the event, its explanation or tracking reference and the staff member |
| money-service | `POST /ledger/bank-balance/checkpoints/repairs/{repairId}/disposition` | Exempt | Moves no money and writes no ledger entry. `bank_balance_checkpoint_request` keeps each step with its request id, the staff member, the reason, the revision it was taken on, a digest of its body and its answer, in the transaction of the step, and the repair keeps the disposition and the request that made it |
| money-service | `POST /ledger/bank-balance/checkpoints/restart` | Exempt | Moves no money and writes no ledger entry. `bank_balance_checkpoint_request` keeps each step with its request id, the staff member, the reason, the revision it was taken on, a digest of its body and its answer, in the transaction of the step, and `bank_balance_checkpoint_restart` keeps the stop, the head and the generation left, with the staff member |
| money-service | `POST /ledger/bank-balance/coverage-obligations/{obligationId}/end` | Exempt | Moves no money and writes no ledger entry. `bank_balance_checkpoint_request` keeps each step with its request id, the staff member, the reason, the revision it was taken on, a digest of its body and its answer, in the transaction of the step, and the obligation keeps the request that ended it |
| money-aggregation-service | `POST /money/aggregation/get-money-sum-by-address` | Exempt | Reads a sum and changes nothing |
| money-query-service | `POST /money/query/recharges-waiting-for-address/{messageId}/close` | Exempt | Already recorded in `recharge_waiting_for_address` with the staff member, the reason and the reference, and the row stays |
| money-query-service | `POST /money/query/parked-records/{topic}/{partition}/{offset}/process-again` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| money-query-service | `POST /money/query/parked-records/{topic}/{partition}/{offset}/close` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| event-flow-service | `POST /flows/parked-records/{topic}/{partition}/{offset}/process-again` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| event-flow-service | `POST /flows/parked-records/{topic}/{partition}/{offset}/close` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| remittance-service | `POST /remittance/request` | Exempt | Moves money. The `remittance` row keeps the remittance, its request id and its state |
| remittance-service | `POST /remittance/transfer-proof` | Exempt | Reads the terms of a bank remittance after the debit |
| remittance-service | `POST /remittance/reviews/{remittanceId}/retry` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| remittance-service | `POST /remittance/reviews/{remittanceId}/refund` | Exempt | Already recorded in `review_action` with the staff member and the reason |
| remittance-service | `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| remittance-service | `POST /remittance/reviews/{remittanceId}/close-as-paid` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| remittance-service | `POST /remittance/reviews/{remittanceId}/close-as-not-paid` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| remittance-service | `POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| remittance-service | `POST /remittance/reviews/{remittanceId}/close-refused-refund` | Exempt | Already recorded in `review_action` with the staff member, the reason and the reference |
| wallet-service | `POST /wallet/top-ups` | Exempt | Moves money. `outlast_saga` keeps each top-up under its request id with its order and its state, and the ledger keeps the credit or the void with the request id |
| wallet-service | `POST /wallet/parked-records/{topic}/{partition}/{offset}/process-again` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| wallet-service | `POST /wallet/parked-records/{topic}/{partition}/{offset}/close` | Exempt | Already recorded in `kafka_parked_record` with the staff member, the reason and the reference, and the row stays |
| wallet-service | `POST /wallet/reviews/{requestId}/ask-again` | Exempt | Already recorded in `top_up_review_action` with the staff member, the reason, the reference and what the bank answered, and the rows are only added |
| wallet-service | `POST /wallet/reviews/{requestId}/resolve` | Exempt | Already recorded in `top_up_review_action` with the staff member, the reason and the reference, and above the amount one person settles in `approval_request` |
| wallet-service | `POST /wallet/ledger-findings/{findingId}/accept` | Exempt | Moves no money. Already recorded in `top_up_ledger_finding_action` with the staff member, the reason, the reference and what both sides showed, and the rows are only added |
| wallet-service | `POST /wallet/ledger-findings/{findingId}/withdraw` | Exempt | Moves no money. Already recorded in `top_up_ledger_finding_action` with the staff member, the reason and the reference, and the rows are only added |
| shop-server | `POST /api/orders` | Exempt | The demo shop stands for a company outside JayPay. Its orders live in its memory and change nothing JayPay holds, and the checkout session it opens is kept by payment-service |
| shop-server | `POST /api/orders/{orderId}/confirm` | Exempt | Reads the checkout session from JayPay and changes only the order in the memory of the demo shop |

## Approvals

An action of staff that moves money without an answer of the bank waits for approval by its amount, as decision [0077](decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md) reads. The routes `POST {prefix}/approvals/{approvalId}/approve`, `approve-as-admin`, `refuse` and `cancel`, with the prefix `/money`, `/remittance` or `/settlement`, come from `jaypay_common::approval_book` and are not in `web.rs`, so the check does not read them. Each writes one row of `approval_decision` with the staff member, the decision, the reason code, the reason and the reference, in the transaction that changes `approval_request`. A trigger refuses any UPDATE or DELETE of `approval_decision`. The request itself is written as a `REQUESTED` row, the sweep writes `EXPIRED` and `OVERTAKEN` rows without a staff member, and the action writes `CARRIED_OUT` in the transaction that moves the money. `POST /ledger/staff-alone-actions` of money-service, which counts what a staff member acted on alone in a day, is called only by remittance-service and payment-service, and `staff_alone_action` keeps every count with the service, the action, the subject and the amount.

A hold past its time is ended by no route: the round `expire-holds` of money-service ends it, and `ledger_hold` keeps `money-service` as `ended_by` with the reason `EXPIRED_PAST_ITS_TIME` and when, and `ledger_command` keeps the command `HOLD_EXPIRE` with `money-service` as its caller.

## Reading the history

| Route | Who reads it | Through |
| --- | --- | --- |
| `GET /memberships/{id}/changes` | A viewer, an operator or an admin; the member itself without the staff names | The admin console gateway, the customer site gateway |
| `GET /banking/account/{membershipId}/changes` | A viewer, an operator or an admin; the member itself without the staff names | The admin console gateway, the customer site gateway |
| `GET /banking/statement-reconciliation/differences/{differenceId}/changes` | A viewer, an operator or an admin | The admin console gateway |
| `GET /ledger/bank-balance/differences/{differenceId}/changes` | A viewer, an operator or an admin | The admin console gateway |
| `GET /merchants/{merchantId}/api-key-changes` | A viewer, an operator or an admin; the merchant itself, as the signed-in member or with its API key, without the staff names | The admin console gateway, the customer site gateway, or payment-service directly with the API key, as decision 0064 reads |

The history of a bank account shows only the last four characters of an account number after `****`, and `****` alone for a number of four characters or fewer, to staff and to the member alike. The stored rows hold no number, only the ids of the accounts.

Each answers `{"changes": [...], "nextBefore": ...}`, newest first, 50 rows unless `size` asks for 1 to 200, and the rows older than `before` when it is given, like `GET /merchants/{merchantId}/changes`.

## What the check does not catch

- It reads the source text, because an axum `Router` does not list its routes. A route added through a helper that does not call `.route("...", ...)` in `web.rs` is not seen.
- It sees that a Recorded route writes a row for one request. It does not see every branch of a handler.
- A change made by a Kafka handler, a scheduler or a migration has no route, and the table does not list it.

## The history of a member

Every sign-up and edit writes one row to `membership_change` for each field it set or changed, `NAME`, `EMAIL`, `ADDRESS`, `VALID` or `CORP`, with the value before and after, in the transaction of the change, and a trigger refuses every update and delete of the rows. The email is kept sealed, as in `membership`. The row names who made the change: `MEMBER` for a request of the customer site, `STAFF` with the staff member of `X-JayPay-Staff`, a reason code and a reason, or `SYSTEM` with `INSIDE_THE_NETWORK` and the calling service of `X-JayPay-Service` for a sign-up from inside the network that names no person, with `service_proof` `PROVEN` or `DECLARED`, see [Service identity](../SECURITY.md#service-identity). Such a sign-up that names no service either is refused with 403 `SERVICE_NOT_NAMED`. A sign-up that Keycloak refuses writes `SYSTEM` rows with `SIGN_UP_UNDONE`, the service `membership-service` and `service_proof` `SELF` when the member is removed. An edit needs `reasonCode`, `reason` and an optional `reference` and the staff member from every caller but the member itself, and the member itself may not make itself corporate. Decision [0069](decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) and [docs/change-records.md](change-records.md).
