# API contract

The endpoints of the Java version 0.9.0, which `make contract` generated from its controllers. Every service in this repository answers them the same way, whether it runs the Java image or the Rust code, and the smoke and end-to-end tests check that. Change this file by hand only together with the service that changes the endpoint. It lists every HTTP endpoint with its query parameters and the fields of its request and response bodies, as a caller sees them in JSON. The names in braces in a path are path variables.

| Type | In JSON |
| --- | --- |
| `string` | a string |
| `boolean` | `true` or `false` |
| `int32` | an integer from -2147483648 to 2147483647 |
| `int64` | an integer from -9223372036854775808 to 9223372036854775807 |
| `decimal` | an amount: an integer written as a JSON number, without a fraction or an exponent |
| `instant` | a string with a UTC time in ISO 8601 and 0, 3, 6 or 9 digits of fraction, such as `2026-11-30T09:15:00.123456Z` |
| `one of A, B` | a string that is one of the names |
| `object` | an object, with its fields in the rows that follow as `name.field` |
| `list of T` | an array of T, with the fields of its items as `name[].field` |

The contract does not say which fields may be missing or null, and it leaves out status codes, error bodies and headers.

Every endpoint of a service that uses PostgreSQL can answer 503 with `{"error": "DATABASE_BUSY", "message": "..."}` and `Retry-After: 1`: every connection of the service was in use and the request got none within the wait of the pool, 3 seconds unless `DATABASE_POOL_WAIT_MS` says otherwise. The caller sends the request again, with the same request id where the endpoint takes one.

Every such endpoint can also answer 503 with `{"error": "RECORD_BUSY", "message": "..."}` and `Retry-After: 1`: another request held a record this one needed for longer than the service waits for a lock, 1 second unless set, or PostgreSQL ended the transaction to break a deadlock. The request changed nothing, and the same request can be sent again.

A request body is a JSON object, and each field is read only in its own JSON type: a `string` is a JSON string, an amount and any other number is a JSON integer, and a `boolean` is `true` or `false`. A number sent as a string, a string sent as a number, an amount with a fraction or an exponent such as `1000.0` or `1e3`, and `"true"` or `1` for a boolean are refused with 400, like a body that is not JSON. A field the endpoint does not name is ignored, and a field name sent twice makes the body unreadable. The Java version 0.9.0 took these looser forms, see decision 0099.

The two endpoints under `/banking/firmbanking/recharge` exist only in the Rust version of banking-service. They take the place of the Axon commands `RequestFirmBankingCommand` and `RollbackFirmBankingRequestCommand` of the top-up saga, the Rust version of money-service calls them from the saga behind `POST /money/increase-eda`, the gateway does not route them, and `make contract` did not generate them, so they were added by hand with that service. `POST /money/increase/void` and `POST /banking/firmbanking/void` also exist only in the Rust version: remittance-service calls them before a refund by hand, payment-service calls `POST /banking/firmbanking/void` when a person closes a payout as not paid, and the gateway does not route them. `POST /banking/firmbanking/close-as-not-paid` exists only in the Rust version too, remittance-service and payment-service call it when a person closes a remittance or a payout as not paid and the bank does not answer the cancel, and the gateway does not route it. The seven endpoints under `/banking/statement-reconciliation` exist only in the Rust version and came with the reconciliation of each day with the statement of the bank, see decision 0079. `GET /banking/statement-reconciliation/statements/{day}` lists the revisions the bank issued for a day, newest first, and what each changed from the one before it, and answers 404 `STATEMENT_NOT_FOUND` for a day without a statement and 400 `INVALID_DAY` for a day not written as `YYYY-MM-DD`. `GET /banking/statement-reconciliation/balance` answers the first day after `after` with its `state`, `NOTHING_YET`, `NOT_DUE_YET`, `NOT_RECONCILED` or `RECONCILED`, and the figures of the revision in force only when it is reconciled; money-service calls it, and the gateway does not route it. The five endpoints under `/ledger/bank-balance` of money-service came with the comparison of the `BANK` account of the ledger with the balance of the bank, see decision 0080, and the same rules as those of the statement apply to their actions. Only staff reach them through the admin console gateway, a viewer reads and an operator acts, and they were added by hand. An action reads `reasonCode`, `reason` and `reference` and the staff member from `X-JayPay-Staff`, and is refused with 403 `STAFF_NOT_NAMED` without one, with 400 `EVIDENCE_REQUIRED` when a resolution sends no `reference`, with 404 `DIFFERENCE_NOT_FOUND` and with 409 `DIFFERENCE_STATE_CONFLICT` when the difference is resolved, or already under investigation for an investigation. `POST /banking/firmbanking/inquire` exists only in the Rust version too, remittance-service calls it before it sends a transfer again or refunds one, payment-service before it sends a payout again, when a person asks the bank again and before a close, and the gateway does not route it. `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch` and the fields `reviewReason`, `bankAnswer`, `bankAnsweredAt`, `bankProcessingSince`, `refusalCode`, `refusalMessage` and `bankAnswerMismatch` of `GET /remittance/reviews` came with the inquiry of a remittance in the Rust version. `POST /remittance/reviews/{remittanceId}/close-as-paid` and `/close-as-not-paid` with the field `outcome` of their answer, `POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid`, the field `bankUnreachedSince`, the reasons `BANK_NOT_REACHED` and `REFUNDED_BUT_PAID` and the state `REFUNDED` of `GET /remittance/reviews` came with the closing of a remittance by hand in the Rust version, and were added by hand. The fields `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage` of the answer of `POST /banking/firmbanking/request` were added by the Rust version, and the Java version does not answer them. The same holds for the seven endpoints of payment-service under `/merchants/{merchantId}/api-keys`, `/checkout/sessions` and `/payment/checkout`, which came with the checkout sessions of the Rust version. `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` read the API key of the merchant from the header `Authorization: Bearer <key>`. `POST /checkout/sessions` with an `orderId` the merchant already used answers that session as it is, `EXPIRED` included, when `amount`, `orderName` and `returnUrl` are the same, and 409 `ORDER_ID_REUSED` when any of them differs. The three endpoints `GET /merchants/{merchantId}/payments`, `.../payments/summary` and `.../payouts` came with the reads of a merchant of the Rust version, and `GET /merchants/{merchantId}/changes` with the history of its terms. They and `GET /merchants/{merchantId}` answer the merchant that sends its own API key as `Authorization: Bearer <key>`, the member that the customer site signed in as that merchant, and staff, and refuse any other merchant, see decision 0064. `GET /merchants/{merchantId}/changes` names the staff member of a change only to staff, see decision 0066. `GET /memberships/pending-accounts` and `POST /memberships/pending-accounts/{membershipId}/check-again` came with the sign-ups that stop before the account is confirmed, which only staff reach, and were added by hand. `POST /settlement/payout-stop/lift` takes `reasonCode` and `reference` besides `reason`, like the stop it lifts, and refuses a lift without a known `reasonCode` with 400 `REVIEW_REASON_CODE_UNKNOWN`; the Java version took a reason only. The answers of the payout stop carry the `liftReasonCode` and `liftReference` of the lift. `GET /merchants/{merchantId}/reconciliation` came with the reconciliation of each merchant and answers the same callers. The other three endpoints of that reconciliation, `GET /ledger/merchants` of money-service, which only payment-service calls and the gateway does not route, and `GET /settlement/merchant-reconciliation` and `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` of payment-service, which only staff reach, were added by hand with it, and so were `GET` and `PUT /settlement/merchant-reconciliation/schedule` and `GET /settlement/merchant-reconciliation/schedule/changes`, the schedule of that reconciliation that staff read and a settlement manager changes, see decision 0068. Every endpoint under `/settlement/` of payment-service is reached through the settlement site only, where the gateway checks the role and the groups of the view of each route, see decision 0075. `POST /settlement/payouts/{payoutId}/acknowledge-closed-but-paid`, the state `CLOSED_BUT_PAID` and the field `outcome` of a payout came with the payouts the bank pays after a person closed them as not paid in the Rust version, and were added by hand, see decision 0067. `GET /memberships/{membershipId}/changes`, `GET /banking/account/{membershipId}/changes` and `GET /merchants/{merchantId}/api-key-changes` came with the records of who changed a member, a bank account and an API key, and name the staff member only to staff, see decision 0069. `GET /banking/account/{membershipId}/changes` shows only the last four characters of an account number after `****`, and `****` alone for a number of four characters or fewer, to staff and to the member alike. A row whose `changedBy` is `SYSTEM` names in `service` the workload that made the change, and `service` is null on every other row. Every service of JayPay names itself in the header `X-JayPay-Service` on each call it makes to another, and both gateways remove that header from what they receive. A request from inside the network to `POST /memberships`, `POST /banking/account/register` or `POST /banking/account/register-eda` that sends neither `X-JayPay-Staff` nor `X-JayPay-Customer-Site` must name its service in `X-JayPay-Service`, or it is refused with 403 `SERVICE_NOT_NAMED`. With them `PUT /memberships/{membershipId}`, the two registrations of a bank account and the creating and revoking of an API key read `reasonCode`, `reason` and `reference` and the staff member from `X-JayPay-Staff`, which staff must send, while the member itself through the customer site sends none of them. The refunds added seven endpoints by hand: `POST /ledger/refunds` of money-service, which only payment-service calls, and `POST` and `GET /payments/{paymentId}/refunds`, `GET /merchants/{merchantId}/refunds`, `GET /settlement/refunds` and the two actions under `/settlement/refunds/{refundId}` of payment-service. `POST /payments/{paymentId}/refunds` requires the header `Idempotency-Key`, and it and `GET /payments/{paymentId}/refunds` answer the merchant of the payment with its API key and staff with `X-JayPay-Staff`, see decision 0070. `GET /merchants/{merchantId}/payments` and `.../payments/summary` added the refund fields. Paying out after a refund added `GET /settlement/negative-balances` of payment-service by hand, which only staff reach, the field `offset` of `POST /ledger/payouts`, `afterPayout` of `POST /ledger/refunds` and of every refund, `receivable` of `GET /ledger/merchants` and of the summary of a merchant, `merchantReceivables` of the reconciliation of the ledger, and `size` and `before` of `GET /payments/{paymentId}/refunds`, see decision 0072. A list answers its newest rows first, at most `size`, 50 when it is not sent and 200 at most, and `nextBefore` is the `before` of the next page, or null on the last page. `from` and `to` are instants, `from` included and `to` not, and both are compared with `requestedAt`. The webhooks to merchants added ten endpoints of payment-service by hand: the three actions and the two reads under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries`, the resend of a delivery there, `GET /merchants/{merchantId}/statement`, which answers the same callers as the reads of a merchant with the scope `READ` of a key, and `GET /settlement/webhook-deliveries` and its resend, which only staff reach. The endpoints under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries` answer the merchant with an API key of the scope `WEBHOOK`, the member that the customer site signed in as that merchant, and staff. `signingSecret` is in the answer to the registration and to the rotation only, see decision 0074. The merchant console added `GET /merchants/{merchantId}/statistics` by hand, the fields `grossFees`, `payments`, `failed`, `waitingForPayout`, `timedPayouts` and `secondsToPayout` of the summary of a merchant, and the member that the customer site signed in as the merchant as a caller of `POST /payments/{paymentId}/refunds`, whose refund names `MEMBER` in `requesterKind`, see decision 0078. The approval by amount added eighteen endpoints by hand, see decision 0077: `GET {prefix}/approvals` and `POST {prefix}/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` of money-service under `/money`, remittance-service under `/remittance` and payment-service under `/settlement`, which only staff reach, `POST /ledger/adjustments` of money-service, which only staff reach, and `POST /ledger/staff-alone-actions` and `POST /ledger/bank-claims/answer` of money-service, which only remittance-service and payment-service call and the gateway does not route. It added `aheadOfBank` to `POST /money/refund` and `adjustments`, `paidAheadOfBank`, `bankClaims` and `bankClaimsDifference` to `GET /ledger/reconciliation`. Each action it gates, the closings and the refund of a remittance, the closings of a payout, the resolution of a top-up and an adjustment, answers 202 with the approval request instead of its own body when it waits for approval. `POST /payment/finish-settlement` answers with the same fields as in the Java version, but the Rust version settles a paid payment only when its last payout moved money at the bank and refuses any other paid payment with 409 `PAYOUT_NOT_PAID`, or with 409 `REFUND_IN_PROGRESS` when no payout started and a refund of it is open or it is refunded in full, where the Java version recorded the payout and settled it. `POST /banking/firmbanking/void` and `POST /banking/firmbanking/close-as-not-paid` read `reasonCode`, `reason` and `reference` and the staff member from the field `staff` of the body when a person closes the transfer, because only the gateway may send `X-JayPay-Staff`, and keep who closed it in `bank_transfer_closing` in the transaction that closes it. A void without `staff` must name its service in `X-JayPay-Service`, or it is refused with 403 `SERVICE_NOT_NAMED`, and a close as not paid without `staff`, or with a `staff` that is blank or longer than 200 characters, is refused with 403 `STAFF_NOT_NAMED`. The reports of the settlement site added five endpoints of payment-service by hand, which only staff reach: `GET /settlement/reports/copies` and `GET /settlement/reports/sales`, `/settlement-times`, `/payables` and `/failed-payments`. They answer from copies that a ClickHouse makes from PostgreSQL every minute, each with `copiedAt`, `ageSeconds` and `state`, and answer 503 `COPY_NOT_READY` or `READ_MODEL_NOT_ANSWERING` without them, see decision 0088. The eleven `GET` endpoints of the exports, the ten paths that end in `/export` and `GET /settlement/exports`, exist only in the Rust version and came with the exports of the settlement site. An export answers 400 `EXPORT_TOO_LARGE` with `rows` and `limit` when its filter selects more than 50,000 rows, and 403 `STAFF_NOT_NAMED` to a call that names no staff member. `POST /remittance/reviews/{remittanceId}/close-refused-refund`, the fields `refundRefusal` and `refundRefusedAt` and the reason `REFUND_REFUSED` of `GET /remittance/reviews`, the value `LEDGER` of `decidedBy` and the remittance status `REFUND_CLOSED` came with the closing of a refund the ledger refuses in the Rust version, and were added by hand. The gateway routes them: the three of the keys on the customer site for the signed-in merchant, the list and the revocation on the admin console too, the two under `/payment/checkout` on the customer site behind the customer token, and the two under `/checkout/sessions` on the origin of the customer site without a token check.

| Service | Method | Path |
| --- | --- | --- |
| banking-service | GET | `/banking/account/{membershipId}` |
| banking-service | GET | `/banking/account/{membershipId}/changes` |
| banking-service | GET | `/banking/statement-reconciliation/differences` |
| banking-service | GET | `/banking/statement-reconciliation/differences/{differenceId}/changes` |
| banking-service | GET | `/banking/statement-reconciliation/balance` |
| banking-service | GET | `/banking/statement-reconciliation/runs` |
| banking-service | GET | `/banking/statement-reconciliation/statements/{day}` |
| banking-service | POST | `/banking/account/register` |
| banking-service | POST | `/banking/account/register-eda` |
| banking-service | POST | `/banking/firmbanking/close-as-not-paid` |
| banking-service | POST | `/banking/firmbanking/inquire` |
| banking-service | POST | `/banking/firmbanking/recharge` |
| banking-service | POST | `/banking/firmbanking/recharge/rollback` |
| banking-service | POST | `/banking/firmbanking/request` |
| banking-service | POST | `/banking/firmbanking/void` |
| banking-service | POST | `/banking/info` |
| banking-service | POST | `/banking/statement-reconciliation/differences/{differenceId}/investigate` |
| banking-service | POST | `/banking/statement-reconciliation/differences/{differenceId}/resolve` |
| event-flow-service | GET | `/flows` |
| event-flow-service | GET | `/flows/{flowType}/{flowId}` |
| membership-service | GET | `/memberships` |
| membership-service | GET | `/memberships/address/{addressName}` |
| membership-service | GET | `/memberships/merchants` |
| membership-service | GET | `/memberships/pending-accounts` |
| membership-service | GET | `/memberships/{membershipId}` |
| membership-service | GET | `/memberships/{membershipId}/changes` |
| membership-service | GET | `/memberships/{membershipId}/name` |
| membership-service | POST | `/memberships` |
| membership-service | POST | `/memberships/pending-accounts/{membershipId}/check-again` |
| membership-service | PUT | `/memberships/{membershipId}` |
| money-aggregation-service | POST | `/money/aggregation/get-money-sum-by-address` |
| money-query-service | GET | `/money/query/get-money-sum-by-address/{address}` |
| money-service | GET | `/ledger/bank-balance/comparisons` |
| money-service | GET | `/ledger/bank-balance/differences` |
| money-service | GET | `/ledger/bank-balance/differences/{differenceId}/changes` |
| money-service | GET | `/ledger/merchants` |
| money-service | GET | `/ledger/reconciliation` |
| money-service | GET | `/money/approvals` |
| money-service | GET | `/money/late-work` |
| money-service | GET | `/money/reviews` |
| money-service | GET | `/money/top-ups/{membershipId}` |
| money-service | POST | `/ledger/adjustments` |
| money-service | POST | `/ledger/bank-claims/answer` |
| money-service | POST | `/ledger/bank-balance/differences/{differenceId}/investigate` |
| money-service | POST | `/ledger/bank-balance/differences/{differenceId}/resolve` |
| money-service | POST | `/ledger/payouts` |
| money-service | POST | `/ledger/payouts/confirm` |
| money-service | POST | `/ledger/refunds` |
| money-service | POST | `/ledger/staff-alone-actions` |
| money-service | POST | `/ledger/transfers/confirm` |
| money-service | POST | `/money/approvals/{approvalId}/approve` |
| money-service | POST | `/money/approvals/{approvalId}/approve-as-admin` |
| money-service | POST | `/money/approvals/{approvalId}/cancel` |
| money-service | POST | `/money/approvals/{approvalId}/refuse` |
| money-service | POST | `/money/create-member-money` |
| money-service | POST | `/money/decrease` |
| money-service | POST | `/money/decrease/void` |
| money-service | POST | `/money/increase` |
| money-service | POST | `/money/increase-eda` |
| money-service | POST | `/money/increase/void` |
| money-service | POST | `/money/late-work/deadlines/{deadlineId}/run-again` |
| money-service | POST | `/money/late-work/messages/{messageId}/cancel` |
| money-service | POST | `/money/member-money` |
| money-service | POST | `/money/refund` |
| money-service | POST | `/money/reviews/{requestId}/ask-again` |
| money-service | POST | `/money/reviews/{requestId}/resolve` |
| payment-service | DELETE | `/merchants/{merchantId}/api-keys/{keyId}` |
| payment-service | GET | `/checkout/sessions/{sessionId}` |
| payment-service | GET | `/merchants/{merchantId}` |
| payment-service | GET | `/merchants/{merchantId}/api-key-changes` |
| payment-service | GET | `/merchants/{merchantId}/api-keys` |
| payment-service | GET | `/merchants/{merchantId}/changes` |
| payment-service | GET | `/merchants/{merchantId}/payments` |
| payment-service | GET | `/merchants/{merchantId}/payments/summary` |
| payment-service | GET | `/merchants/{merchantId}/payouts` |
| payment-service | GET | `/merchants/{merchantId}/reconciliation` |
| payment-service | GET | `/merchants/{merchantId}/refund-controls` |
| payment-service | GET | `/merchants/{merchantId}/refund-controls/changes` |
| payment-service | GET | `/merchants/{merchantId}/refunds` |
| payment-service | GET | `/merchants/{merchantId}/statement` |
| payment-service | GET | `/merchants/{merchantId}/statistics` |
| payment-service | GET | `/merchants/{merchantId}/webhook-deliveries` |
| payment-service | GET | `/merchants/{merchantId}/webhook-endpoints` |
| payment-service | GET | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/changes` |
| payment-service | GET | `/payment/checkout/{sessionId}` |
| payment-service | GET | `/payment/history/{membershipId}` |
| payment-service | GET | `/payment/normal-status` |
| payment-service | GET | `/payment/reviews` |
| payment-service | GET | `/payments/{paymentId}/refunds` |
| payment-service | GET | `/settlement/approvals` |
| payment-service | GET | `/settlement/approvals/export` |
| payment-service | GET | `/settlement/exports` |
| payment-service | GET | `/settlement/exports/export` |
| payment-service | GET | `/settlement/merchant-reconciliation` |
| payment-service | GET | `/settlement/merchant-reconciliation/export` |
| payment-service | GET | `/settlement/merchant-reconciliation/schedule` |
| payment-service | GET | `/settlement/merchant-reconciliation/schedule/changes` |
| payment-service | GET | `/settlement/merchant-reconciliation/schedule/changes/export` |
| payment-service | GET | `/settlement/negative-balances` |
| payment-service | GET | `/settlement/negative-balances/export` |
| payment-service | GET | `/settlement/payout-stop` |
| payment-service | GET | `/settlement/payout-stop/merchants` |
| payment-service | GET | `/settlement/payout-stop/merchants/export` |
| payment-service | GET | `/settlement/payouts` |
| payment-service | GET | `/settlement/payouts/export` |
| payment-service | GET | `/settlement/refunds` |
| payment-service | GET | `/settlement/refunds/export` |
| payment-service | GET | `/settlement/reports/copies` |
| payment-service | GET | `/settlement/reports/failed-payments` |
| payment-service | GET | `/settlement/reports/payables` |
| payment-service | GET | `/settlement/reports/sales` |
| payment-service | GET | `/settlement/reports/settlement-times` |
| payment-service | GET | `/settlement/unpaid-payments` |
| payment-service | GET | `/settlement/unpaid-payments/export` |
| payment-service | GET | `/settlement/webhook-deliveries` |
| payment-service | GET | `/settlement/webhook-deliveries/export` |
| payment-service | POST | `/checkout/sessions` |
| payment-service | POST | `/merchants/{merchantId}/api-keys` |
| payment-service | POST | `/merchants/{merchantId}/webhook-deliveries/{deliveryId}/resend` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/disable` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/rotate-signing-secret` |
| payment-service | POST | `/payment/checkout/{sessionId}/approve` |
| payment-service | POST | `/payment/finish-settlement` |
| payment-service | POST | `/payment/request` |
| payment-service | POST | `/payment/reviews/{paymentId}/close` |
| payment-service | POST | `/payment/reviews/{paymentId}/retry` |
| payment-service | POST | `/payments/{paymentId}/refunds` |
| payment-service | POST | `/settlement/approvals/{approvalId}/approve` |
| payment-service | POST | `/settlement/approvals/{approvalId}/approve-as-admin` |
| payment-service | POST | `/settlement/approvals/{approvalId}/cancel` |
| payment-service | POST | `/settlement/approvals/{approvalId}/refuse` |
| payment-service | POST | `/settlement/merchant-reconciliation/{merchantId}/reconcile-again` |
| payment-service | POST | `/settlement/payout-stop` |
| payment-service | POST | `/settlement/payout-stop/lift` |
| payment-service | POST | `/settlement/payouts/{payoutId}/acknowledge` |
| payment-service | POST | `/settlement/payouts/{payoutId}/acknowledge-closed-but-paid` |
| payment-service | POST | `/settlement/payouts/{payoutId}/ask-again` |
| payment-service | POST | `/settlement/payouts/{payoutId}/close-as-not-paid` |
| payment-service | POST | `/settlement/payouts/{payoutId}/close-as-paid` |
| payment-service | POST | `/settlement/payouts/{payoutId}/new-attempt` |
| payment-service | POST | `/settlement/refunds/{refundId}/approve` |
| payment-service | POST | `/settlement/refunds/{refundId}/ask-again` |
| payment-service | POST | `/settlement/refunds/{refundId}/close` |
| payment-service | POST | `/settlement/refunds/{refundId}/refuse` |
| payment-service | POST | `/settlement/unpaid-payments/{paymentId}/settle-again` |
| payment-service | POST | `/settlement/webhook-deliveries/{deliveryId}/resend` |
| payment-service | PUT | `/merchants/{merchantId}` |
| payment-service | PUT | `/merchants/{merchantId}/refund-controls` |
| payment-service | PUT | `/settlement/merchant-reconciliation/schedule` |
| remittance-service | GET | `/remittance/approvals` |
| remittance-service | GET | `/remittance/reviews` |
| remittance-service | GET | `/remittance/{membershipId}` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/approve` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/approve-as-admin` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/cancel` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/refuse` |
| remittance-service | POST | `/remittance/request` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-not-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-refused-refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/confirm-bank-mismatch` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/retry` |

132 endpoints.

## banking-service

### GET `/banking/account/{membershipId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `aggregateIdentifier` | `string` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `linkedStatusIsValid` | `boolean` |
| `membershipId` | `string` |
| `registeredBankAccountId` | `string` |

### GET `/banking/account/{membershipId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].accountAfter.bankAccountNumber` | `string` |
| `changes[].accountAfter.bankName` | `string` |
| `changes[].accountAfter.linkedStatusIsValid` | `boolean` |
| `changes[].accountAfter.registeredBankAccountId` | `string` |
| `changes[].accountBefore.bankAccountNumber` | `string` |
| `changes[].accountBefore.bankName` | `string` |
| `changes[].accountBefore.linkedStatusIsValid` | `boolean` |
| `changes[].accountBefore.registeredBankAccountId` | `string` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, MEMBER, SYSTEM` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, INSIDE_THE_NETWORK` |
| `changes[].reference` | `string` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `nextBefore` | `int64` |

### GET `/banking/statement-reconciliation/balance`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `date` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `beforeTheFirstStatement` | `int64` |
| `bookedAfterTheCutOff` | `int64` |
| `closingBalance` | `int64` |
| `cutOff` | `instant` |
| `day` | `date` |
| `movedOther` | `int64` |
| `movedPayouts` | `int64` |
| `movedRemittances` | `int64` |
| `outcome` | `one of STATEMENT_NOT_ISSUED, BANK_DID_NOT_ANSWER, STATEMENT_DOES_NOT_ADD_UP` |
| `revision` | `int32` |
| `state` | `one of NOTHING_YET, NOT_DUE_YET, NOT_RECONCILED, RECONCILED` |
| `statementDifferences` | `int64` |

### GET `/banking/statement-reconciliation/differences`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `state` | `one of unresolved, all` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `differences[].bankAmount` | `int64` |
| `differences[].bankLines` | `int32` |
| `differences[].day` | `date` |
| `differences[].differenceId` | `int64` |
| `differences[].followsDifferenceId` | `int64` |
| `differences[].foundAt` | `instant` |
| `differences[].kind` | `one of ONLY_AT_THE_BANK, ONLY_IN_OUR_RECORDS, AMOUNT_DIFFERS, BOOKED_TWICE_AT_THE_BANK` |
| `differences[].ourAmount` | `int64` |
| `differences[].ourStatus` | `one of PENDING, SUCCEEDED, FAILED, CANCELLED, REFUSED_BUT_MOVED` |
| `differences[].requestId` | `string` |
| `differences[].resolution` | `one of MATCHED_LATER, SUPERSEDED, CORRECTED_BY_THE_BANK, RESOLVED_BY_STAFF` |
| `differences[].resolvedAt` | `instant` |
| `differences[].revision` | `int32` |
| `differences[].state` | `one of OPEN, INVESTIGATING, RESOLVED` |
| `nextBefore` | `int64` |

### GET `/banking/statement-reconciliation/differences/{differenceId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].action` | `one of FOUND, INVESTIGATE, RESOLVE, MATCHED_LATER, SUPERSEDED, CORRECTED_BY_THE_BANK` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, SYSTEM` |
| `changes[].differenceId` | `int64` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, BANK_STATEMENT` |
| `changes[].reference` | `string` |
| `changes[].revision` | `int32` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `changes[].stateAfter` | `one of OPEN, INVESTIGATING, RESOLVED` |
| `changes[].stateBefore` | `one of OPEN, INVESTIGATING` |
| `nextBefore` | `int64` |

### GET `/banking/statement-reconciliation/runs`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `runs[].attempts` | `int32` |
| `runs[].day` | `date` |
| `runs[].differences` | `int32` |
| `runs[].firstTriedAt` | `instant` |
| `runs[].lastRecheckedAt` | `instant` |
| `runs[].lastTriedAt` | `instant` |
| `runs[].matched` | `int32` |
| `runs[].outcome` | `one of STATEMENT_NOT_ISSUED, BANK_DID_NOT_ANSWER, STATEMENT_DOES_NOT_ADD_UP, MATCHED, DIFFERENCES_FOUND` |
| `runs[].rechecks` | `int32` |
| `runs[].reconciledAt` | `instant` |
| `runs[].revision` | `int32` |
| `runs[].runId` | `int64` |

### GET `/banking/statement-reconciliation/statements/{day}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `day` | `date` |
| `revisions[].changes.amountsChanged[].after` | `int64` |
| `revisions[].changes.amountsChanged[].before` | `int64` |
| `revisions[].changes.amountsChanged[].requestId` | `string` |
| `revisions[].changes.amountsChanged[].transactionNumber` | `int64` |
| `revisions[].changes.closingBalance.after` | `int64` |
| `revisions[].changes.closingBalance.before` | `int64` |
| `revisions[].changes.linesAdded[].amount` | `int64` |
| `revisions[].changes.linesAdded[].bookedAt` | `instant` |
| `revisions[].changes.linesAdded[].requestId` | `string` |
| `revisions[].changes.linesAdded[].transactionNumber` | `int64` |
| `revisions[].changes.linesRemoved[].amount` | `int64` |
| `revisions[].changes.linesRemoved[].bookedAt` | `instant` |
| `revisions[].changes.linesRemoved[].requestId` | `string` |
| `revisions[].changes.linesRemoved[].transactionNumber` | `int64` |
| `revisions[].changes.openingBalance.after` | `int64` |
| `revisions[].changes.openingBalance.before` | `int64` |
| `revisions[].closingBalance` | `int64` |
| `revisions[].inForce` | `boolean` |
| `revisions[].lines[].amount` | `int64` |
| `revisions[].lines[].bookedAt` | `instant` |
| `revisions[].lines[].requestId` | `string` |
| `revisions[].lines[].transactionNumber` | `int64` |
| `revisions[].openingBalance` | `int64` |
| `revisions[].receivedAt` | `instant` |
| `revisions[].revision` | `int32` |

### POST `/banking/account/register`

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `membershipId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `valid` | `boolean` |

Response body: `object`

| Field | Type |
| --- | --- |
| `aggregateIdentifier` | `string` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `linkedStatusIsValid` | `boolean` |
| `membershipId` | `string` |
| `registeredBankAccountId` | `string` |

### POST `/banking/account/register-eda`

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `membershipId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `valid` | `boolean` |

Response body: none

### POST `/banking/firmbanking/close-as-not-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestId` | `string` |
| `staff` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of VOIDED, FAILED, APPLIED, BANK_ANSWER_UNKNOWN, CLOSED_AS_NOT_PAID` |
| `requestId` | `string` |

### POST `/banking/firmbanking/inquire`

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankDecision` | `one of ACCEPTED, REFUSED` |
| `moneyMoved` | `boolean` |
| `outcome` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, STILL_PROCESSING, VOIDED, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER` |
| `refusalCode` | `one of NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, LIMIT_EXCEEDED, HOLDER_MISMATCH, BANK_ERROR, OTHER` |
| `refusalMessage` | `string` |
| `requestId` | `string` |

### POST `/banking/firmbanking/recharge`

Request body: `object`

| Field | Type |
| --- | --- |
| `fromBankAccountNumber` | `string` |
| `fromBankName` | `string` |
| `moneyAmount` | `int64` |
| `rechargeRequestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `moneyAmount` | `int64` |
| `rechargeRequestId` | `string` |
| `status` | `int32` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |

### POST `/banking/firmbanking/recharge/rollback`

Request body: `object`

| Field | Type |
| --- | --- |
| `rechargeRequestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of FINISHED, UNCONFIRMED, REFUSED` |
| `rechargeRequestId` | `string` |

### POST `/banking/firmbanking/request`

Request body: `object`

| Field | Type |
| --- | --- |
| `moneyAmount` | `decimal` |
| `requestId` | `string` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `fromBankAccountNumber` | `string` |
| `fromBankName` | `string` |
| `moneyAmount` | `int64` |
| `requestId` | `string` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `transferStatus` | `one of PENDING, SUCCEEDED, FAILED, CANCELLED` |
| `bankDecision` | `one of ACCEPTED, REFUSED` |
| `moneyMoved` | `boolean` |
| `refusalCode` | `one of NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, LIMIT_EXCEEDED, HOLDER_MISMATCH, BANK_ERROR, OTHER` |
| `refusalMessage` | `string` |

### POST `/banking/firmbanking/void`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestId` | `string` |
| `staff` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of VOIDED, FAILED, APPLIED, BANK_ANSWER_UNKNOWN` |
| `requestId` | `string` |

### POST `/banking/info`

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `valid` | `boolean` |

### POST `/banking/statement-reconciliation/differences/{differenceId}/investigate`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAmount` | `int64` |
| `bankLines` | `int32` |
| `day` | `date` |
| `differenceId` | `int64` |
| `followsDifferenceId` | `int64` |
| `foundAt` | `instant` |
| `kind` | `one of ONLY_AT_THE_BANK, ONLY_IN_OUR_RECORDS, AMOUNT_DIFFERS, BOOKED_TWICE_AT_THE_BANK` |
| `ourAmount` | `int64` |
| `ourStatus` | `one of PENDING, SUCCEEDED, FAILED, CANCELLED, REFUSED_BUT_MOVED` |
| `requestId` | `string` |
| `resolution` | `one of MATCHED_LATER, SUPERSEDED, CORRECTED_BY_THE_BANK, RESOLVED_BY_STAFF` |
| `resolvedAt` | `instant` |
| `revision` | `int32` |
| `state` | `one of OPEN, INVESTIGATING, RESOLVED` |

### POST `/banking/statement-reconciliation/differences/{differenceId}/resolve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAmount` | `int64` |
| `bankLines` | `int32` |
| `day` | `date` |
| `differenceId` | `int64` |
| `followsDifferenceId` | `int64` |
| `foundAt` | `instant` |
| `kind` | `one of ONLY_AT_THE_BANK, ONLY_IN_OUR_RECORDS, AMOUNT_DIFFERS, BOOKED_TWICE_AT_THE_BANK` |
| `ourAmount` | `int64` |
| `ourStatus` | `one of PENDING, SUCCEEDED, FAILED, CANCELLED, REFUSED_BUT_MOVED` |
| `requestId` | `string` |
| `resolution` | `one of MATCHED_LATER, SUPERSEDED, CORRECTED_BY_THE_BANK, RESOLVED_BY_STAFF` |
| `resolvedAt` | `instant` |
| `revision` | `int32` |
| `state` | `one of OPEN, INVESTIGATING, RESOLVED` |

## event-flow-service

### GET `/flows`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `flowType` | `string` | no |
| `status` | `string` | no |

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].failedStep` | `string` |
| `[].flowId` | `string` |
| `[].flowType` | `string` |
| `[].lastStep` | `string` |
| `[].membershipId` | `string` |
| `[].startedAt` | `string` |
| `[].status` | `string` |
| `[].stepCount` | `int32` |
| `[].updatedAt` | `string` |

### GET `/flows/{flowType}/{flowId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `failedStep` | `string` |
| `flowId` | `string` |
| `flowType` | `string` |
| `lastStep` | `string` |
| `membershipId` | `string` |
| `startedAt` | `string` |
| `status` | `string` |
| `stepCount` | `int32` |
| `steps` | `list of object` |
| `steps[].occurredAt` | `string` |
| `steps[].outcome` | `string` |
| `steps[].reason` | `string` |
| `steps[].service` | `string` |
| `steps[].step` | `string` |
| `updatedAt` | `string` |

## membership-service

### GET `/memberships`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `page` | `int32` | no |
| `search` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `members` | `list of object` |
| `members[].corp` | `boolean` |
| `members[].membershipId` | `string` |
| `members[].name` | `string` |
| `members[].valid` | `boolean` |
| `page` | `int32` |
| `size` | `int32` |
| `total` | `int64` |

### GET `/memberships/address/{addressName}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].address` | `string` |
| `[].corp` | `boolean` |
| `[].email` | `string` |
| `[].membershipId` | `string` |
| `[].name` | `string` |
| `[].valid` | `boolean` |

### GET `/memberships/merchants`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].corp` | `boolean` |
| `[].membershipId` | `string` |
| `[].name` | `string` |

### GET `/memberships/pending-accounts`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].checks` | `int32` |
| `[].givenUp` | `boolean` |
| `[].membershipId` | `string` |
| `[].name` | `string` |
| `[].pendingSince` | `instant` |

### GET `/memberships/{membershipId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
| `valid` | `boolean` |

### GET `/memberships/{membershipId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, MEMBER, SYSTEM` |
| `changes[].field` | `one of NAME, EMAIL, ADDRESS, VALID, CORP` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, INSIDE_THE_NETWORK, SIGN_UP_UNDONE` |
| `changes[].reference` | `string` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `changes[].valueAfter` | `string` |
| `changes[].valueBefore` | `string` |
| `nextBefore` | `int64` |

### GET `/memberships/{membershipId}/name`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `corp` | `boolean` |
| `membershipId` | `string` |
| `name` | `string` |

### POST `/memberships`

Request body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `name` | `string` |
| `password` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
| `valid` | `boolean` |

### POST `/memberships/pending-accounts/{membershipId}/check-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `membershipId` | `string` |
| `outcome` | `one of ACCOUNT_CREATED, SIGN_UP_UNDONE` |

### PUT `/memberships/{membershipId}`

Request body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `valid` | `boolean` |

Response body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
| `valid` | `boolean` |

## money-aggregation-service

### POST `/money/aggregation/get-money-sum-by-address`

Request body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |

Response body: `int64`

## money-query-service

### GET `/money/query/get-money-sum-by-address/{address}`

Request body: none

Response body: `int64`

## money-service

### GET `/ledger/bank-balance/comparisons`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `comparisons[].attempts` | `int32` |
| `comparisons[].bankBalance` | `int64` |
| `comparisons[].bookedAfterTheCutOff` | `int64` |
| `comparisons[].comparedAt` | `instant` |
| `comparisons[].comparisonId` | `int64` |
| `comparisons[].cutOff` | `instant` |
| `comparisons[].day` | `date` |
| `comparisons[].firstTriedAt` | `instant` |
| `comparisons[].lastTriedAt` | `instant` |
| `comparisons[].ledgerBalance` | `int64` |
| `comparisons[].openingBalances` | `int64` |
| `comparisons[].outcome` | `one of STATEMENT_NOT_RECONCILED, BANKING_DID_NOT_ANSWER, AGREES, EXPLAINED, DIFFERENCE_FOUND` |
| `comparisons[].payoutsInFlight` | `int64` |
| `comparisons[].remittancesInFlight` | `int64` |
| `comparisons[].statementDifferences` | `int64` |
| `comparisons[].statementRevision` | `int32` |
| `comparisons[].topUpsInFlight` | `int64` |
| `comparisons[].unexplained` | `int64` |
| `nextBefore` | `int64` |

### GET `/ledger/bank-balance/differences`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `state` | `one of unresolved, all` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `differences[].amount` | `int64` |
| `differences[].closedByDay` | `date` |
| `differences[].day` | `date` |
| `differences[].differenceId` | `int64` |
| `differences[].foundAt` | `instant` |
| `differences[].resolution` | `one of CLOSED_BY_A_LATER_DAY, RESOLVED_BY_STAFF` |
| `differences[].resolvedAt` | `instant` |
| `differences[].state` | `one of OPEN, INVESTIGATING, RESOLVED` |
| `nextBefore` | `int64` |

### GET `/ledger/bank-balance/differences/{differenceId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].action` | `one of FOUND, INVESTIGATE, RESOLVE, CLOSED_BY_A_LATER_DAY` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, SYSTEM` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, BANK_BALANCE` |
| `changes[].reference` | `string` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `changes[].stateAfter` | `one of OPEN, INVESTIGATING, RESOLVED` |
| `changes[].stateBefore` | `one of OPEN, INVESTIGATING` |
| `nextBefore` | `int64` |

### GET `/ledger/merchants`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `int64` | no |
| `size` | `int32` | no |
| `upTo` | `int64` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `feeRevenue` | `int64` |
| `merchants` | `list of object` |
| `merchants[].confirmedPayouts` | `int64` |
| `merchants[].merchantId` | `string` |
| `merchants[].openPayouts` | `int64` |
| `merchants[].payables` | `int64` |
| `merchants[].receivable` | `int64` |
| `merchants[].refunds` | `int64` |
| `nextAfter` | `string` |

### GET `/ledger/reconciliation`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `adjustments` | `int64` |
| `bank` | `int64` |
| `bankClaims` | `int64` |
| `bankClaimsDifference` | `int64` |
| `bankTransferClearing` | `object` |
| `bankTransferClearing.balance` | `int64` |
| `bankTransferClearing.items` | `int64` |
| `bankTransferClearing.oldestItemAgeSeconds` | `int64` |
| `difference` | `int64` |
| `directTopUpClearing` | `object` |
| `directTopUpClearing.balance` | `int64` |
| `directTopUpClearing.items` | `int64` |
| `directTopUpClearing.oldestItemAgeSeconds` | `int64` |
| `feeRevenue` | `int64` |
| `merchantPayables` | `int64` |
| `merchantReceivables` | `int64` |
| `mismatchedWalletCount` | `int64` |
| `mismatchedWallets` | `list of object` |
| `mismatchedWallets[].ledgerBalance` | `int64` |
| `mismatchedWallets[].membershipId` | `string` |
| `mismatchedWallets[].walletBalance` | `int64` |
| `paidAheadOfBank` | `int64` |
| `rechargeSuspense` | `object` |
| `rechargeSuspense.balance` | `int64` |
| `rechargeSuspense.items` | `int64` |
| `rechargeSuspense.oldestItemAgeSeconds` | `int64` |
| `unbalancedEntries` | `int64` |
| `walletBalances` | `int64` |
| `wallets` | `int64` |

### GET `/money/approvals`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].action` | `string` |
| `[].amount` | `int64` |
| `[].approvalId` | `int64` |
| `[].decisions` | `list of object` |
| `[].decisions[].decidedAt` | `instant` |
| `[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `[].decisions[].reason` | `string` |
| `[].decisions[].reasonCode` | `string` |
| `[].decisions[].reference` | `string` |
| `[].decisions[].staff` | `string` |
| `[].detail` | `object` |
| `[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `[].outcome` | `string` |
| `[].reason` | `string` |
| `[].reasonCode` | `string` |
| `[].reference` | `string` |
| `[].requestedAt` | `instant` |
| `[].requestedBy` | `string` |
| `[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `[].subject` | `string` |
| `[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### GET `/money/late-work`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `deadlines[].ageSeconds` | `int64` |
| `deadlines[].attempts` | `int32` |
| `deadlines[].deadlineId` | `string` |
| `deadlines[].dueAt` | `instant` |
| `deadlines[].failed` | `boolean` |
| `deadlines[].kind` | `string` |
| `deadlines[].lastError` | `string` |
| `deadlines[].requestId` | `string` |
| `messages[].ageSeconds` | `int64` |
| `messages[].attempts` | `int32` |
| `messages[].kind` | `string` |
| `messages[].lastError` | `string` |
| `messages[].messageId` | `string` |
| `messages[].publishedAt` | `instant` |
| `messages[].requestId` | `string` |

### GET `/money/reviews`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].ageSeconds` | `int64` |
| `[].amount` | `int64` |
| `[].attempts` | `int32` |
| `[].deadlineId` | `string` |
| `[].lastError` | `string` |
| `[].membershipId` | `string` |
| `[].requestId` | `string` |
| `[].reviewNeededAt` | `instant` |
| `[].state` | `one of ROLLBACK_UNCONFIRMED, DEADLINE_FAILED` |

### GET `/money/top-ups/{membershipId}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].status` | `one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED` |

### POST `/ledger/adjustments`

Request body: `object`

| Field | Type |
| --- | --- |
| `incident` | `string` |
| `lines` | `list of object` |
| `lines[].accountOwner` | `string` |
| `lines[].accountType` | `string` |
| `lines[].amount` | `int64` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `adjustmentId` | `int64` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `entryKey` | `string` |
| `incident` | `string` |
| `lines` | `list of object` |
| `lines[].accountOwner` | `string` |
| `lines[].accountType` | `string` |
| `lines[].amount` | `int64` |
| `proposedBy` | `string` |

### POST `/ledger/bank-claims/answer`

Request body: `object`

| Field | Type |
| --- | --- |
| `bankPaid` | `boolean` |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |
| `status` | `one of SETTLED, RECOVERABLE` |

### POST `/ledger/bank-balance/differences/{differenceId}/investigate`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `closedByDay` | `date` |
| `day` | `date` |
| `differenceId` | `int64` |
| `foundAt` | `instant` |
| `resolution` | `one of CLOSED_BY_A_LATER_DAY, RESOLVED_BY_STAFF` |
| `resolvedAt` | `instant` |
| `state` | `one of OPEN, INVESTIGATING, RESOLVED` |

### POST `/ledger/bank-balance/differences/{differenceId}/resolve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `closedByDay` | `date` |
| `day` | `date` |
| `differenceId` | `int64` |
| `foundAt` | `instant` |
| `resolution` | `one of CLOSED_BY_A_LATER_DAY, RESOLVED_BY_STAFF` |
| `resolvedAt` | `instant` |
| `state` | `one of OPEN, INVESTIGATING, RESOLVED` |

### POST `/ledger/payouts`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `debitRequestId` | `string` |
| `fee` | `decimal` |
| `merchantId` | `string` |
| `offset` | `decimal` |
| `paymentId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `merchantId` | `string` |
| `paymentId` | `string` |

### POST `/ledger/payouts/confirm`

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |

### POST `/ledger/refunds`

Request body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `decimal` |
| `debitRequestId` | `string` |
| `fee` | `decimal` |
| `merchantId` | `string` |
| `payerId` | `string` |
| `paymentId` | `string` |
| `refundId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `entryKey` | `string` |
| `fee` | `int64` |
| `paymentId` | `string` |
| `refundId` | `string` |

### POST `/ledger/staff-alone-actions`

Request body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `limit` | `int64` |
| `service` | `string` |
| `staff` | `string` |
| `subject` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `recorded` | `boolean` |
| `totalBefore` | `int64` |

### POST `/ledger/transfers/confirm`

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

### POST `/money/approvals/{approvalId}/approve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/money/approvals/{approvalId}/approve-as-admin`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/money/approvals/{approvalId}/cancel`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/money/approvals/{approvalId}/refuse`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/money/create-member-money`

Request body: `object`

| Field | Type |
| --- | --- |
| `membershipId` | `string` |

Response body: none

### POST `/money/decrease`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `bankTransfer` | `boolean` |
| `fee` | `decimal` |
| `merchantId` | `string` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `moneyChangingRequestId` | `string` |
| `moneyChangingResultStatus` | `int32` |
| `moneyChangingType` | `int32` |

### POST `/money/decrease/void`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of VOIDED, FAILED, APPLIED, NOT_SETTLED` |
| `requestId` | `string` |

### POST `/money/increase`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `bankTransfer` | `boolean` |
| `fee` | `decimal` |
| `merchantId` | `string` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `moneyChangingRequestId` | `string` |
| `moneyChangingResultStatus` | `int32` |
| `moneyChangingType` | `int32` |

### POST `/money/increase-eda`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `bankTransfer` | `boolean` |
| `fee` | `decimal` |
| `merchantId` | `string` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `moneyChangingRequestId` | `string` |
| `moneyChangingResultStatus` | `int32` |
| `moneyChangingType` | `int32` |

### POST `/money/increase/void`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of VOIDED, FAILED, APPLIED, NOT_SETTLED` |
| `requestId` | `string` |

### POST `/money/late-work/deadlines/{deadlineId}/run-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `deadlineId` | `string` |
| `outcome` | `one of SCHEDULED` |
| `requestId` | `string` |

### POST `/money/late-work/messages/{messageId}/cancel`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `messageId` | `string` |
| `outcome` | `one of CANCELLED` |
| `requestId` | `string` |

### POST `/money/member-money`

Request body: `object`

| Field | Type |
| --- | --- |
| `targetMembershipIds` | `list of string` |

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].balance` | `int64` |
| `[].memberMoneyId` | `string` |
| `[].membershipId` | `string` |

### POST `/money/reviews/{requestId}/ask-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of REFUNDED, UNCONFIRMED, REFUSED, NOT_ANSWERED` |
| `requestId` | `string` |

### POST `/money/reviews/{requestId}/resolve`

Request body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of REFUNDED, CHARGED` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of REFUNDED, CHARGED` |
| `requestId` | `string` |

### POST `/money/refund`

Request body: `object`

| Field | Type |
| --- | --- |
| `aheadOfBank` | `boolean` |
| `refundedRequestId` | `string` |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `moneyChangingRequestId` | `string` |
| `moneyChangingResultStatus` | `int32` |
| `moneyChangingType` | `int32` |

## payment-service

### DELETE `/merchants/{merchantId}/api-keys/{keyId}`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `keyId` | `int64` |
| `prefix` | `string` |
| `revokedAt` | `instant` |

### GET `/checkout/sessions/{sessionId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `createdAt` | `instant` |
| `expiresAt` | `instant` |
| `merchantId` | `string` |
| `orderId` | `string` |
| `orderName` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### GET `/merchants/{merchantId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |
| `suspendedAt` | `instant` |
| `suspensionReason` | `string` |
| `suspensionReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, HISTORY_STARTED` |

### GET `/merchants/{merchantId}/api-key-changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].action` | `one of ISSUED, REVOKED` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, MEMBER` |
| `changes[].keyId` | `int64` |
| `changes[].prefix` | `string` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `nextBefore` | `int64` |

### GET `/merchants/{merchantId}/api-keys`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].createdAt` | `instant` |
| `[].keyId` | `int64` |
| `[].prefix` | `string` |
| `[].revokedAt` | `instant` |
| `[].scopes` | `list of string` |

### GET `/merchants/{merchantId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, SYSTEM` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, ENROLLED, HISTORY_STARTED` |
| `changes[].reference` | `string` |
| `changes[].staff` | `string` |
| `changes[].term` | `one of FEE_RATE, STATUS` |
| `changes[].valueAfter` | `string` |
| `changes[].valueBefore` | `string` |
| `nextBefore` | `int64` |

### GET `/merchants/{merchantId}/payments`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `from` | `instant` | no |
| `orderId` | `string` | no |
| `size` | `int32` | no |
| `status` | `one of REQUESTED, PAID, FAILED, SETTLED` | no |
| `to` | `instant` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `payments` | `list of object` |
| `payments[].amount` | `int64` |
| `payments[].approvedAt` | `instant` |
| `payments[].fee` | `int64` |
| `payments[].feeRateBasisPoints` | `int32` |
| `payments[].orderId` | `string` |
| `payments[].paymentId` | `int64` |
| `payments[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payments[].payout` | `int64` |
| `payments[].refundableAmount` | `int64` |
| `payments[].refundedAmount` | `int64` |
| `payments[].requestId` | `string` |
| `payments[].requestedAt` | `instant` |
| `payments[].unpaidReason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, NO_BANK_ACCOUNT, BANK_ACCOUNT_NOT_VALID, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` |

### GET `/merchants/{merchantId}/payments/summary`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `from` | `instant` | no |
| `to` | `instant` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `count` | `int64` |
| `failed` | `int64` |
| `fees` | `int64` |
| `from` | `instant` |
| `grossFees` | `int64` |
| `merchantId` | `string` |
| `notPaidOut` | `int64` |
| `paidOut` | `int64` |
| `payments` | `int64` |
| `receivable` | `int64` |
| `refunds` | `int64` |
| `sales` | `int64` |
| `secondsToPayout` | `int64` |
| `timedPayouts` | `int64` |
| `to` | `instant` |
| `waitingForPayout` | `int64` |

### GET `/merchants/{merchantId}/payouts`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `from` | `instant` | no |
| `size` | `int32` | no |
| `to` | `instant` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `payouts` | `list of object` |
| `payouts[].amount` | `int64` |
| `payouts[].answeredAt` | `instant` |
| `payouts[].bankAccountNumber` | `string` |
| `payouts[].bankName` | `string` |
| `payouts[].notPaidReason` | `one of PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_REFUSED` |
| `payouts[].payments` | `list of object` |
| `payouts[].payments[].attempt` | `int32` |
| `payouts[].payments[].paymentId` | `int64` |
| `payouts[].payoutId` | `int64` |
| `payouts[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `payouts[].refusalCode` | `string` |
| `payouts[].requestId` | `string` |
| `payouts[].requestedAt` | `instant` |

### GET `/merchants/{merchantId}/reconciliation`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `checkedAt` | `instant` |
| `merchantId` | `string` |
| `since` | `instant` |
| `status` | `one of NOT_CHECKED, RECONCILED, NOT_RECONCILED` |

### GET `/merchants/{merchantId}/refund-controls`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `dailyAmountLimit` | `int64` |
| `dailyCountLimit` | `int32` |
| `merchantId` | `string` |
| `refundsEnabled` | `boolean` |

### GET `/merchants/{merchantId}/refund-controls/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes` | `list of object` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, MEMBER, SYSTEM` |
| `changes[].dailyAmountLimit` | `int64` |
| `changes[].dailyAmountLimitBefore` | `int64` |
| `changes[].dailyCountLimit` | `int32` |
| `changes[].dailyCountLimitBefore` | `int32` |
| `changes[].merchantId` | `string` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].refundsEnabled` | `boolean` |
| `changes[].refundsEnabledBefore` | `boolean` |
| `changes[].staff` | `string` |
| `nextBefore` | `int64` |

### GET `/merchants/{merchantId}/refunds`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `refunds` | `list of object` |
| `refunds[].afterPayout` | `boolean` |
| `refunds[].amount` | `int64` |
| `refunds[].approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `refunds[].concludedAt` | `instant` |
| `refunds[].feeBack` | `int64` |
| `refunds[].ledgerEntryKey` | `string` |
| `refunds[].memo` | `string` |
| `refunds[].merchantId` | `string` |
| `refunds[].merchantShare` | `int64` |
| `refunds[].orderId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### GET `/merchants/{merchantId}/statement`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `from` | `instant` | yes |
| `to` | `instant` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `fees` | `int64` |
| `feesBack` | `int64` |
| `from` | `instant` |
| `lines` | `list of object` |
| `lines[].amount` | `int64` |
| `lines[].at` | `instant` |
| `lines[].fee` | `int64` |
| `lines[].feeBack` | `int64` |
| `lines[].kind` | `one of SALE, REFUND` |
| `lines[].net` | `int64` |
| `lines[].orderId` | `string` |
| `lines[].paymentId` | `int64` |
| `lines[].refundId` | `int64` |
| `merchantId` | `string` |
| `net` | `int64` |
| `refunds` | `int64` |
| `sales` | `int64` |
| `to` | `instant` |

### GET `/merchants/{merchantId}/statistics`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `from` | `instant` | yes |
| `timeZone` | `string` | no |
| `to` | `instant` | yes |
| `unit` | `one of DAY, WEEK, MONTH` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `buckets` | `array` |
| `buckets[].count` | `int64` |
| `buckets[].failed` | `int64` |
| `buckets[].fees` | `int64` |
| `buckets[].grossFees` | `int64` |
| `buckets[].notPaidOut` | `int64` |
| `buckets[].paidOut` | `int64` |
| `buckets[].payments` | `int64` |
| `buckets[].receivable` | `int64` |
| `buckets[].refunds` | `int64` |
| `buckets[].sales` | `int64` |
| `buckets[].secondsToPayout` | `int64` |
| `buckets[].start` | `instant` |
| `buckets[].timedPayouts` | `int64` |
| `buckets[].waitingForPayout` | `int64` |
| `from` | `instant` |
| `merchantId` | `string` |
| `timeZone` | `string` |
| `to` | `instant` |
| `total` | `object` |
| `total.count` | `int64` |
| `total.failed` | `int64` |
| `total.fees` | `int64` |
| `total.grossFees` | `int64` |
| `total.notPaidOut` | `int64` |
| `total.paidOut` | `int64` |
| `total.payments` | `int64` |
| `total.receivable` | `int64` |
| `total.refunds` | `int64` |
| `total.sales` | `int64` |
| `total.secondsToPayout` | `int64` |
| `total.timedPayouts` | `int64` |
| `total.waitingForPayout` | `int64` |
| `unit` | `one of DAY, WEEK, MONTH` |

### GET `/merchants/{merchantId}/webhook-deliveries`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of PENDING, SUCCEEDED, FAILED` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `deliveries` | `list of object` |
| `deliveries[].attempts` | `int32` |
| `deliveries[].createdAt` | `instant` |
| `deliveries[].deliveredAt` | `instant` |
| `deliveries[].deliveryId` | `int64` |
| `deliveries[].deliveryStatus` | `one of PENDING, SUCCEEDED, FAILED` |
| `deliveries[].endpointId` | `int64` |
| `deliveries[].eventId` | `string` |
| `deliveries[].eventType` | `one of refund.created, refund.awaiting_approval, refund.succeeded, refund.refused` |
| `deliveries[].failedAt` | `instant` |
| `deliveries[].lastError` | `string` |
| `deliveries[].lastStatusCode` | `int32` |
| `deliveries[].lastTriedAt` | `instant` |
| `deliveries[].merchantId` | `string` |
| `deliveries[].nextAttemptAt` | `instant` |
| `deliveries[].refundId` | `int64` |
| `deliveries[].url` | `string` |
| `nextBefore` | `int64` |

### GET `/merchants/{merchantId}/webhook-endpoints`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `endpoints` | `list of object` |
| `endpoints[].createdAt` | `instant` |
| `endpoints[].disabledAt` | `instant` |
| `endpoints[].endpointId` | `int64` |
| `endpoints[].endpointStatus` | `one of ENABLED, DISABLED` |
| `endpoints[].merchantId` | `string` |
| `endpoints[].previousSigningSecretValidUntil` | `instant` |
| `endpoints[].url` | `string` |

### GET `/merchants/{merchantId}/webhook-endpoints/{endpointId}/changes`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes` | `list of object` |
| `changes[].change` | `one of CREATED, DISABLED, SIGNING_SECRET_ROTATED` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].changedBy` | `one of STAFF, MEMBER` |
| `changes[].endpointId` | `int64` |
| `changes[].member` | `string` |
| `changes[].merchantId` | `string` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].staff` | `string` |
| `changes[].url` | `string` |
| `nextBefore` | `int64` |

### GET `/payment/checkout/{sessionId}`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `createdAt` | `instant` |
| `expiresAt` | `instant` |
| `merchantId` | `string` |
| `orderId` | `string` |
| `orderName` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### GET `/payment/history/{membershipId}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].approvedAt` | `instant` |
| `[].fee` | `int64` |
| `[].feeRateBasisPoints` | `int32` |
| `[].franchiseId` | `string` |
| `[].paymentId` | `int64` |
| `[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `[].payout` | `int64` |
| `[].requestId` | `string` |
| `[].requestMembershipId` | `string` |
| `[].requestPrice` | `int64` |
| `[].requestedAt` | `instant` |

### GET `/payment/normal-status`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].approvedAt` | `instant` |
| `[].fee` | `int64` |
| `[].feeRateBasisPoints` | `int32` |
| `[].franchiseId` | `string` |
| `[].paymentId` | `int64` |
| `[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `[].payout` | `int64` |
| `[].requestId` | `string` |
| `[].requestMembershipId` | `string` |
| `[].requestPrice` | `int64` |
| `[].requestedAt` | `instant` |

### GET `/payment/reviews`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].ageSeconds` | `int64` |
| `[].amount` | `int64` |
| `[].attempts` | `int32` |
| `[].franchiseId` | `string` |
| `[].lastError` | `string` |
| `[].paymentId` | `int64` |
| `[].requestId` | `string` |
| `[].requestMembershipId` | `string` |
| `[].requestedAt` | `instant` |
| `[].state` | `one of REQUESTED` |

### GET `/payments/{paymentId}/refunds`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `refunds` | `list of object` |
| `refunds[].afterPayout` | `boolean` |
| `refunds[].amount` | `int64` |
| `refunds[].approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `refunds[].concludedAt` | `instant` |
| `refunds[].feeBack` | `int64` |
| `refunds[].ledgerEntryKey` | `string` |
| `refunds[].memo` | `string` |
| `refunds[].merchantId` | `string` |
| `refunds[].merchantShare` | `int64` |
| `refunds[].orderId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### GET `/settlement/approvals`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].action` | `string` |
| `[].amount` | `int64` |
| `[].approvalId` | `int64` |
| `[].decisions` | `list of object` |
| `[].decisions[].decidedAt` | `instant` |
| `[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `[].decisions[].reason` | `string` |
| `[].decisions[].reasonCode` | `string` |
| `[].decisions[].reference` | `string` |
| `[].decisions[].staff` | `string` |
| `[].detail` | `object` |
| `[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `[].outcome` | `string` |
| `[].reason` | `string` |
| `[].reasonCode` | `string` |
| `[].reference` | `string` |
| `[].requestedAt` | `instant` |
| `[].requestedBy` | `string` |
| `[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `[].subject` | `string` |
| `[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### GET `/settlement/approvals/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` | no |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`approvalId`, `action`, `subject`, `amount`, `needed`, `why`, `requestedBy`, `reasonCode`, `reason`, `reference`, `detail`, `status`, `outcome`, `requestedAt`, `decisions`

### GET `/settlement/exports`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `exports` | `list of object` |
| `exports[].exportId` | `int64` |
| `exports[].exportedAt` | `instant` |
| `exports[].fileName` | `string` |
| `exports[].filter` | `string` |
| `exports[].format` | `one of CSV` |
| `exports[].groups` | `string` |
| `exports[].list` | `string` |
| `exports[].memberIds` | `one of WHOLE, MASKED` |
| `exports[].outcome` | `one of EXPORTED, TOO_MANY_ROWS` |
| `exports[].role` | `string` |
| `exports[].rows` | `int64` |
| `exports[].staff` | `string` |
| `exports[].view` | `string` |
| `nextBefore` | `int64` |

### GET `/settlement/exports/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`exportId`, `exportedAt`, `staff`, `role`, `groups`, `view`, `list`, `filter`, `format`, `memberIds`, `outcome`, `rows`, `fileName`

### GET `/settlement/merchant-reconciliation`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `checkedAt` | `instant` |
| `mismatches` | `list of object` |
| `mismatches[].equation` | `one of SALES, PAYABLES, OPEN_PAYOUTS, CONFIRMED_PAYOUTS, SETTLED_PAYOUTS, FEES, RECEIVABLE` |
| `mismatches[].expected` | `int64` |
| `mismatches[].firstSeenAt` | `instant` |
| `mismatches[].found` | `int64` |
| `mismatches[].holdsPayouts` | `boolean` |
| `mismatches[].givenUp` | `int64` |
| `mismatches[].inFlight` | `int64` |
| `mismatches[].lastCheckedAt` | `instant` |
| `mismatches[].merchantId` | `string` |
| `mismatches[].mismatchId` | `int64` |

### GET `/settlement/merchant-reconciliation/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`mismatchId`, `merchantId`, `equation`, `expected`, `inFlight`, `found`, `givenUp`, `firstSeenAt`, `lastCheckedAt`, `holdsPayouts`

### GET `/settlement/merchant-reconciliation/schedule`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changedAt` | `instant` |
| `checkedAt` | `instant` |
| `dueAt` | `instant` |
| `everySeconds` | `int64` |

### GET `/settlement/merchant-reconciliation/schedule/changes`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].changedAt` | `instant` |
| `[].everySecondsAfter` | `int64` |
| `[].everySecondsBefore` | `int64` |
| `[].reason` | `string` |
| `[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `[].reference` | `string` |
| `[].staff` | `string` |

### GET `/settlement/merchant-reconciliation/schedule/changes/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`changedAt`, `staff`, `everySecondsBefore`, `everySecondsAfter`, `reasonCode`, `reason`, `reference`

### GET `/settlement/negative-balances`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `merchants` | `list of object` |
| `merchants[].balance` | `int64` |
| `merchants[].merchantId` | `string` |
| `merchants[].negativeSince` | `instant` |
| `merchants[].overdue` | `boolean` |
| `merchants[].owed` | `int64` |
| `merchants[].receivable` | `int64` |

### GET `/settlement/negative-balances/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`merchantId`, `balance`, `owed`, `receivable`, `negativeSince`, `overdue`

### GET `/settlement/payout-stop`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `cause` | `one of LEDGER_DOES_NOT_RECONCILE, STAFF` |
| `liftReason` | `string` |
| `liftReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `liftReference` | `string` |
| `liftedAt` | `instant` |
| `liftedBy` | `string` |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |
| `stoppedBy` | `string` |

### GET `/settlement/payout-stop/merchants`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].cause` | `one of LEDGER_DOES_NOT_RECONCILE, STAFF` |
| `[].liftReason` | `string` |
| `[].liftReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `[].liftReference` | `string` |
| `[].liftedAt` | `instant` |
| `[].liftedBy` | `string` |
| `[].merchantId` | `string` |
| `[].reason` | `string` |
| `[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `[].reference` | `string` |
| `[].stopped` | `boolean` |
| `[].stoppedAt` | `instant` |
| `[].stoppedBy` | `string` |

### GET `/settlement/payout-stop/merchants/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`merchantId`, `stopped`, `cause`, `stoppedAt`, `stoppedBy`, `reasonCode`, `reason`, `reference`, `liftedAt`, `liftedBy`, `liftReasonCode`, `liftReason`, `liftReference`

### GET `/settlement/payouts`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `string` | yes |

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].acknowledgedAt` | `instant` |
| `[].amount` | `int64` |
| `[].answeredAt` | `instant` |
| `[].attempt` | `int32` |
| `[].bankAccountNumber` | `string` |
| `[].bankName` | `string` |
| `[].lastAttempt` | `boolean` |
| `[].merchantId` | `string` |
| `[].outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `[].paymentId` | `int64` |
| `[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `[].payoutId` | `int64` |
| `[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `[].refusalCode` | `string` |
| `[].refusalMessage` | `string` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].waitingSeconds` | `int64` |

### GET `/settlement/payouts/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` | yes |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`payoutId`, `requestId`, `paymentId`, `attempt`, `merchantId`, `amount`, `bankName`, `bankAccountLast4`, `payoutStatus`, `refusalCode`, `refusalMessage`, `paymentStatus`, `lastAttempt`, `requestedAt`, `answeredAt`, `acknowledgedAt`, `outcome`, `waitingSeconds`

### GET `/settlement/refunds`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64` |
| `refunds` | `list of object` |
| `refunds[].afterPayout` | `boolean` |
| `refunds[].amount` | `int64` |
| `refunds[].approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `refunds[].concludedAt` | `instant` |
| `refunds[].feeBack` | `int64` |
| `refunds[].ledgerEntryKey` | `string` |
| `refunds[].memo` | `string` |
| `refunds[].merchantId` | `string` |
| `refunds[].merchantShare` | `int64` |
| `refunds[].orderId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### GET `/settlement/refunds/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` | yes |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`refundId`, `paymentId`, `merchantId`, `payerId`, `amount`, `feeBack`, `merchantShare`, `reason`, `memo`, `requesterKind`, `requester`, `reference`, `refundStatus`, `refusalReason`, `approvalReason`, `afterPayout`, `ledgerEntryKey`, `requestedAt`, `concludedAt`

### GET `/settlement/unpaid-payments`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].franchiseId` | `string` |
| `[].paidAt` | `instant` |
| `[].paymentId` | `int64` |
| `[].payoutId` | `int64` |
| `[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `[].reason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, NO_BANK_ACCOUNT, BANK_ACCOUNT_NOT_VALID, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` |
| `[].requestId` | `string` |
| `[].waitingSeconds` | `int64` |

### GET `/settlement/unpaid-payments/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `reason` | `one of the reasons of `GET /settlement/unpaid-payments`` | no |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`paymentId`, `requestId`, `franchiseId`, `amount`, `reason`, `paidAt`, `waitingSeconds`, `payoutId`, `payoutStatus`

### GET `/settlement/webhook-deliveries`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of PENDING, SUCCEEDED, FAILED` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `deliveries` | `list of object` |
| `deliveries[].attempts` | `int32` |
| `deliveries[].createdAt` | `instant` |
| `deliveries[].deliveredAt` | `instant` |
| `deliveries[].deliveryId` | `int64` |
| `deliveries[].deliveryStatus` | `one of PENDING, SUCCEEDED, FAILED` |
| `deliveries[].endpointId` | `int64` |
| `deliveries[].eventId` | `string` |
| `deliveries[].eventType` | `one of refund.created, refund.awaiting_approval, refund.succeeded, refund.refused` |
| `deliveries[].failedAt` | `instant` |
| `deliveries[].lastError` | `string` |
| `deliveries[].lastStatusCode` | `int32` |
| `deliveries[].lastTriedAt` | `instant` |
| `deliveries[].merchantId` | `string` |
| `deliveries[].nextAttemptAt` | `instant` |
| `deliveries[].refundId` | `int64` |
| `deliveries[].url` | `string` |
| `nextBefore` | `int64` |

### GET `/settlement/webhook-deliveries/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`deliveryId`, `eventId`, `eventType`, `refundId`, `endpointId`, `merchantId`, `url`, `deliveryStatus`, `attempts`, `lastStatusCode`, `lastError`, `lastTriedAt`, `nextAttemptAt`, `deliveredAt`, `failedAt`, `createdAt`

### POST `/checkout/sessions`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `orderId` | `string` |
| `orderName` | `string` |
| `returnUrl` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `createdAt` | `instant` |
| `expiresAt` | `instant` |
| `merchantId` | `string` |
| `orderId` | `string` |
| `orderName` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### POST `/merchants/{merchantId}/api-keys`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `scopes` | `list of string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `key` | `string` |
| `keyId` | `int64` |
| `prefix` | `string` |
| `scopes` | `list of string` |

### POST `/merchants/{merchantId}/webhook-deliveries/{deliveryId}/resend`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `attempts` | `int32` |
| `createdAt` | `instant` |
| `deliveredAt` | `instant` |
| `deliveryId` | `int64` |
| `deliveryStatus` | `one of PENDING, SUCCEEDED, FAILED` |
| `endpointId` | `int64` |
| `eventId` | `string` |
| `eventType` | `one of refund.created, refund.awaiting_approval, refund.succeeded, refund.refused` |
| `failedAt` | `instant` |
| `lastError` | `string` |
| `lastStatusCode` | `int32` |
| `lastTriedAt` | `instant` |
| `merchantId` | `string` |
| `nextAttemptAt` | `instant` |
| `refundId` | `int64` |
| `url` | `string` |

### POST `/merchants/{merchantId}/webhook-endpoints`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `url` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `disabledAt` | `instant` |
| `endpointId` | `int64` |
| `endpointStatus` | `one of ENABLED, DISABLED` |
| `merchantId` | `string` |
| `previousSigningSecretValidUntil` | `instant` |
| `signingSecret` | `string` |
| `url` | `string` |

### POST `/merchants/{merchantId}/webhook-endpoints/{endpointId}/disable`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `disabledAt` | `instant` |
| `endpointId` | `int64` |
| `endpointStatus` | `one of ENABLED, DISABLED` |
| `merchantId` | `string` |
| `previousSigningSecretValidUntil` | `instant` |
| `url` | `string` |

### POST `/merchants/{merchantId}/webhook-endpoints/{endpointId}/rotate-signing-secret`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `disabledAt` | `instant` |
| `endpointId` | `int64` |
| `endpointStatus` | `one of ENABLED, DISABLED` |
| `merchantId` | `string` |
| `previousSigningSecretValidUntil` | `instant` |
| `signingSecret` | `string` |
| `url` | `string` |

### POST `/payment/checkout/{sessionId}/approve`

Request body: `object`

| Field | Type |
| --- | --- |
| `membershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `createdAt` | `instant` |
| `expiresAt` | `instant` |
| `merchantId` | `string` |
| `orderId` | `string` |
| `orderName` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### POST `/payment/finish-settlement`

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `alreadySettled` | `boolean` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |

### POST `/payment/request`

Request body: `object`

| Field | Type |
| --- | --- |
| `franchiseId` | `string` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `decimal` |

Response body: `object`

| Field | Type |
| --- | --- |
| `approvedAt` | `instant` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |

### POST `/payment/reviews/{paymentId}/close`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `approvedAt` | `instant` |
| `debit` | `one of VOIDED, FAILED, APPLIED` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |

### POST `/payment/reviews/{paymentId}/retry`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `approvedAt` | `instant` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |

### POST `/payments/{paymentId}/refunds`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `expectedRefundableAmount` | `decimal` |
| `memo` | `string` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `concludedAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/approvals/{approvalId}/approve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/settlement/approvals/{approvalId}/approve-as-admin`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/settlement/approvals/{approvalId}/cancel`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/settlement/approvals/{approvalId}/refuse`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/settlement/merchant-reconciliation/{merchantId}/reconcile-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `checkedAt` | `instant` |
| `merchantId` | `string` |
| `mismatches` | `list of object` |
| `mismatches[].equation` | `one of SALES, PAYABLES, OPEN_PAYOUTS, CONFIRMED_PAYOUTS, SETTLED_PAYOUTS, FEES, RECEIVABLE` |
| `mismatches[].expected` | `int64` |
| `mismatches[].firstSeenAt` | `instant` |
| `mismatches[].found` | `int64` |
| `mismatches[].holdsPayouts` | `boolean` |
| `mismatches[].givenUp` | `int64` |
| `mismatches[].inFlight` | `int64` |
| `mismatches[].lastCheckedAt` | `instant` |
| `mismatches[].merchantId` | `string` |
| `mismatches[].mismatchId` | `int64` |
| `since` | `instant` |
| `status` | `one of NOT_CHECKED, RECONCILED, NOT_RECONCILED` |

### POST `/settlement/payout-stop`

Request body: `object`

| Field | Type |
| --- | --- |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `cause` | `one of LEDGER_DOES_NOT_RECONCILE, STAFF` |
| `liftReason` | `string` |
| `liftReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `liftReference` | `string` |
| `liftedAt` | `instant` |
| `liftedBy` | `string` |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |
| `stoppedBy` | `string` |

### POST `/settlement/payout-stop/lift`

Request body: `object`

| Field | Type |
| --- | --- |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `cause` | `one of LEDGER_DOES_NOT_RECONCILE, STAFF` |
| `liftReason` | `string` |
| `liftReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `liftReference` | `string` |
| `liftedAt` | `instant` |
| `liftedBy` | `string` |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |
| `stoppedBy` | `string` |

### POST `/settlement/payouts/{payoutId}/acknowledge`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/payouts/{payoutId}/acknowledge-closed-but-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/payouts/{payoutId}/ask-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/payouts/{payoutId}/close-as-not-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/payouts/{payoutId}/close-as-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/payouts/{payoutId}/new-attempt`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `acknowledgedAt` | `instant` |
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `refusalCode` | `string` |
| `refusalMessage` | `string` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

### POST `/settlement/unpaid-payments/{paymentId}/settle-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `approvedAt` | `instant` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |

### POST `/settlement/refunds/{refundId}/approve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `concludedAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/refunds/{refundId}/ask-again`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `concludedAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/refunds/{refundId}/close`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `concludedAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/refunds/{refundId}/refuse`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `approvalReason` | `one of DAILY_AMOUNT_LIMIT, DAILY_COUNT_LIMIT` |
| `concludedAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/webhook-deliveries/{deliveryId}/resend`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `attempts` | `int32` |
| `createdAt` | `instant` |
| `deliveredAt` | `instant` |
| `deliveryId` | `int64` |
| `deliveryStatus` | `one of PENDING, SUCCEEDED, FAILED` |
| `endpointId` | `int64` |
| `eventId` | `string` |
| `eventType` | `one of refund.created, refund.awaiting_approval, refund.succeeded, refund.refused` |
| `failedAt` | `instant` |
| `lastError` | `string` |
| `lastStatusCode` | `int32` |
| `lastTriedAt` | `instant` |
| `merchantId` | `string` |
| `nextAttemptAt` | `instant` |
| `refundId` | `int64` |
| `url` | `string` |

### PUT `/merchants/{merchantId}`

Request body: `object`

| Field | Type |
| --- | --- |
| `feeRateBasisPoints` | `decimal` |
| `merchantStatus` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |
| `suspendedAt` | `instant` |
| `suspensionReason` | `string` |
| `suspensionReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, HISTORY_STARTED` |

### PUT `/settlement/merchant-reconciliation/schedule`

Request body: `object`

| Field | Type |
| --- | --- |
| `everySeconds` | `int64` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `changedAt` | `instant` |
| `checkedAt` | `instant` |
| `dueAt` | `instant` |
| `everySeconds` | `int64` |

### PUT `/merchants/{merchantId}/refund-controls`

Request body: `object`

| Field | Type |
| --- | --- |
| `dailyAmountLimit` | `int64` |
| `dailyCountLimit` | `int32` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `refundsEnabled` | `boolean` |

Response body: `object`

| Field | Type |
| --- | --- |
| `dailyAmountLimit` | `int64` |
| `dailyCountLimit` | `int32` |
| `merchantId` | `string` |
| `refundsEnabled` | `boolean` |

## remittance-service

### GET `/remittance/approvals`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].action` | `string` |
| `[].amount` | `int64` |
| `[].approvalId` | `int64` |
| `[].decisions` | `list of object` |
| `[].decisions[].decidedAt` | `instant` |
| `[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `[].decisions[].reason` | `string` |
| `[].decisions[].reasonCode` | `string` |
| `[].decisions[].reference` | `string` |
| `[].decisions[].staff` | `string` |
| `[].detail` | `object` |
| `[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `[].outcome` | `string` |
| `[].reason` | `string` |
| `[].reasonCode` | `string` |
| `[].reference` | `string` |
| `[].requestedAt` | `instant` |
| `[].requestedBy` | `string` |
| `[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `[].subject` | `string` |
| `[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### GET `/remittance/reviews`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].ageSeconds` | `int64` |
| `[].amount` | `int64` |
| `[].attempts` | `int32` |
| `[].bankAnswer` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, VOIDED, STILL_PROCESSING, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER, BANKING_DID_NOT_ANSWER` |
| `[].bankAnswerMismatch` | `boolean` |
| `[].bankAnsweredAt` | `instant` |
| `[].bankProcessingSince` | `instant` |
| `[].bankUnreachedSince` | `instant` |
| `[].fromMembershipId` | `string` |
| `[].lastError` | `string` |
| `[].refundRefusal` | `one of NO_DECREASE, DECREASE_NOT_APPLIED, ALREADY_REFUNDED, REFUNDED_IN_PART, NOT_WAITING_FOR_THE_BANK, NOT_REFUNDABLE` |
| `[].refundRefusedAt` | `instant` |
| `[].refusalCode` | `string` |
| `[].refusalMessage` | `string` |
| `[].remittanceId` | `string` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].reviewReason` | `one of REFUNDED_BUT_PAID, REFUND_REFUSED, SWEEP_GAVE_UP, BANK_STILL_PROCESSING, BANK_NOT_REACHED, BANK_ANSWER_MISMATCH` |
| `[].state` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, REFUNDING, REFUNDED, REFUND_CLOSED` |

### GET `/remittance/{membershipId}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].fromMembershipId` | `string` |
| `[].remittanceId` | `string` |
| `[].remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `[].remittanceType` | `int32` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].toBankAccountNumber` | `string` |
| `[].toBankName` | `string` |
| `[].toMembershipId` | `string` |

### POST `/remittance/approvals/{approvalId}/approve`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/remittance/approvals/{approvalId}/approve-as-admin`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/remittance/approvals/{approvalId}/cancel`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/remittance/approvals/{approvalId}/refuse`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `string` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `decisions` | `list of object` |
| `decisions[].decidedAt` | `instant` |
| `decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `decisions[].reason` | `string` |
| `decisions[].reasonCode` | `string` |
| `decisions[].reference` | `string` |
| `decisions[].staff` | `string` |
| `detail` | `object` |
| `needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `outcome` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestedAt` | `instant` |
| `requestedBy` | `string` |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `subject` | `string` |
| `why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |

### POST `/remittance/request`

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `fromMembershipId` | `string` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `fromMembershipId` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `fromMembershipId` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/close-as-not-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `bankAnswer` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, VOIDED, STILL_PROCESSING, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER, BANKING_DID_NOT_ANSWER` |
| `decidedBy` | `one of STAFF, BANK` |
| `fromMembershipId` | `string` |
| `outcome` | `one of ACCEPTED, BANK_SAID_PAID, BANK_SAID_NOT_PAID, BANK_VOIDED, CLOSED_WITHOUT_THE_BANK, NO_TRANSFER` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/close-as-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `bankAnswer` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, VOIDED, STILL_PROCESSING, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER, BANKING_DID_NOT_ANSWER` |
| `decidedBy` | `one of STAFF, BANK` |
| `fromMembershipId` | `string` |
| `outcome` | `one of ACCEPTED, BANK_SAID_PAID, BANK_SAID_NOT_PAID, BANK_VOIDED, CLOSED_WITHOUT_THE_BANK, NO_TRANSFER` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/close-refused-refund`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `bankAnswer` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, VOIDED, STILL_PROCESSING, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER, BANKING_DID_NOT_ANSWER` |
| `decidedBy` | `one of STAFF, LEDGER` |
| `fromMembershipId` | `string` |
| `outcome` | `one of REFUND_CLOSED, LEDGER_REFUNDED, ALREADY_REFUNDED` |
| `refundRefusal` | `one of NO_DECREASE, DECREASE_NOT_APPLIED, ALREADY_REFUNDED, REFUNDED_IN_PART, NOT_WAITING_FOR_THE_BANK, NOT_REFUNDABLE` |
| `refundedBy` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/confirm-bank-mismatch`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `fromMembershipId` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/refund`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `fromMembershipId` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |

### POST `/remittance/reviews/{remittanceId}/retry`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `fromMembershipId` | `string` |
| `remittanceId` | `string` |
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |
