# API contract

Change this file by hand, and only together with the service that changes the endpoint. It lists every HTTP endpoint with its query parameters and the fields of its request and response bodies, as a caller sees them in JSON. The names in braces in a path are path variables.

The [Compose identity rehearsal](runbooks/compose-identity.md) adds two local HTTPS reads. With a discovery bearer token, `GET /.well-known/openid-configuration` returns `issuer` and `jwks_uri`, and `GET /openid/v1/jwks` returns the public signing keys in `keys`. Missing or invalid credentials return 401. The issuer exposes no signing endpoint.

[errors.md](errors.md) has every error code with its status, its meaning and what the caller does. This page names the codes of an endpoint and says only what differs there.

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

Every endpoint of a service that uses PostgreSQL can answer 503 with `{"error": "DATABASE_BUSY", "message": "..."}` and `Retry-After: 1`: every connection of the service was in use and the request got none within the wait of the pool, 3 seconds unless `DATABASE_POOL_WAIT_MS` says otherwise. The caller sends the request again, with the same request id where the endpoint takes one. The same endpoints answer 503 with `{"error": "DATABASE_UNAVAILABLE", "message": "..."}` and `Retry-After: 1` when the request got no connection within that wait while the pool was not full, which is a PostgreSQL that does not answer. The caller sends that request again the same way.

Every such endpoint can also answer 503 with `{"error": "RECORD_BUSY", "message": "..."}` and `Retry-After: 1`: another request held a record this one needed for longer than the service waits for a lock, 1 second unless set, or PostgreSQL ended the transaction to break a deadlock. The request changed nothing, and the same request can be sent again.

Every endpoint of every service can answer 503 with `{"error": "SERVICE_BUSY", "message": "..."}` and `Retry-After: 1`: the service worked on as many requests as it does at once, 64 unless `WORK_AT_ONCE` says otherwise, and refused this one before it read it. The request changed nothing, and the same request can be sent again.

A request body is a JSON object, and each field is read only in its own JSON type: a `string` is a JSON string, an amount and any other number is a JSON integer, and a `boolean` is `true` or `false`. A number sent as a string, a string sent as a number, an amount with a fraction or an exponent such as `1000.0` or `1e3`, and `"true"` or `1` for a boolean are refused with 400, like a body that is not JSON. A field the endpoint does not name is ignored, and a field name sent twice makes the body unreadable. See decision 0099.

Banking reserves each payout attempt key for that attempt. An ordinary transfer request, inquiry, void or staff closure with that key returns HTTP 500 before contacting the bank. This also applies to the transfer IDs derived for a top-up and its reversal. Preserve the original ID and check for a [conflict](runbooks/payout-sender-cutover.md) before retrying. A failed reversal can leave the original charge in place.

The two endpoints under `/banking/firmbanking/recharge` are the charge and the rollback of the top-up saga at banking-service: wallet-service calls them from the saga behind `POST /money/increase-eda`, and the gateway does not route them. `POST /money/increase-eda` and `GET /money/top-ups/{membershipId}` of wallet-service, which the gateway sends there under the paths of money-service, came with the handover of the top-ups, see decision 0168. `POST /money/increase/void` and `POST /banking/firmbanking/void` are calls between services: remittance-service calls them before a refund by hand, payment-service calls `POST /banking/firmbanking/void` when a person closes a payout as not paid, and the gateway does not route them. `POST /banking/firmbanking/close-as-not-paid` is one too, remittance-service and payment-service call it when a person closes a remittance or a payout as not paid and the bank does not answer the cancel, and the gateway does not route it. Seven of the endpoints under `/banking/statement-reconciliation` came with the reconciliation of each day with the statement of the bank, see decision 0079. The other three, `/issues`, `/statements/{day}/in-force` and `/statements/{day}/in-force/lines`, are for money-service, and the gateway does not route them. `GET /banking/statement-reconciliation/statements/{day}` lists the revisions the bank issued for a day, newest first, and what each changed from the one before it, and answers 404 `STATEMENT_NOT_FOUND` for a day without a statement and 400 `INVALID_DAY` for a day not written as `YYYY-MM-DD`. `GET /banking/statement-reconciliation/balance` answers the first day after `after` with its `state`, `NOTHING_YET`, `NOT_DUE_YET`, `NOT_RECONCILED` or `RECONCILED`, and the figures of the revision in force only when it is reconciled; money-service calls it, and the gateway does not route it. The five endpoints under `/ledger/bank-balance` of money-service other than `GET /ledger/bank-balance/checkpoint`, `GET /ledger/bank-balance/checkpoint/works` and the five steps on that checkpoint came with the comparison of the `BANK` account of the ledger with the balance of the bank, see decision 0080, and the same rules as those of the statement apply to their actions. `GET /ledger/bank-balance/checkpoint` came with the repair of the checkpoint of that comparison, see decision [0186](decisions/archive/0.21.0/0186-a-quarantined-checkpoint-of-the-bank-balance-is-repaired-from-its-earliest-wrong-step-and-its-state-keeps-facts.md), and the admin console reads it, for every staff role. `GET /ledger/bank-balance/checkpoint/works`, the works that checkpoint owes a page at a time, came with the console of the checkpoint, and the admin console reads it for every staff role too. `GET /ledger/cash-reconciliation/days` and `GET /ledger/cash-reconciliation/items`, the result of each day of the matching of the lines of the bank with the ledger and its open items, came with decision [0227](decisions/archive/0.22.0/0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md), were added by hand, and the admin console gateway routes them for every staff role, as it does the other reads of the ledger. The five steps of a person on that checkpoint, `POST /ledger/bank-balance/checkpoints/candidates/{candidateId}/approval`, `/checkpoints/repairs/{repairId}/disposition` and `/checkpoints/restart`, `POST /ledger/bank-balance/integrity-findings/events` and `POST /ledger/bank-balance/coverage-obligations/{obligationId}/end`, came with decision [0187](decisions/archive/0.21.0/0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md), and the admin console takes them, an approval for `operator` and the others for `admin`, decision [0189](decisions/archive/0.21.0/0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md). Only staff reach the others through the admin console gateway, a viewer reads and an operator acts, and they were added by hand. An action reads `reasonCode`, `reason` and `reference` and the staff member from `X-JayPay-Staff`, and is refused with 403 `STAFF_NOT_NAMED` without one, with 400 `EVIDENCE_REQUIRED` when a resolution sends no `reference`, with 404 `DIFFERENCE_NOT_FOUND` and with 409 `DIFFERENCE_STATE_CONFLICT` when the difference is resolved, or already under investigation for an investigation. `POST /banking/firmbanking/inquire` is a call between services too, remittance-service calls it before it sends a transfer again or refunds one, payment-service before it sends a payout again, when a person asks the bank again and before a close, and the gateway does not route it. `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch` and the fields `reviewReason`, `bankAnswer`, `bankAnsweredAt`, `bankProcessingSince`, `refusalCode`, `refusalMessage` and `bankAnswerMismatch` of `GET /remittance/reviews` came with the inquiry of a remittance. `POST /remittance/reviews/{remittanceId}/close-as-paid` and `/close-as-not-paid` with the field `outcome` of their answer, `POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid`, the field `bankUnreachedSince`, the reasons `BANK_NOT_REACHED` and `REFUNDED_BUT_PAID` and the state `REFUNDED` of `GET /remittance/reviews` came with the closing of a remittance by hand. The fields `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage` of the answer of `POST /banking/firmbanking/request` say what the bank decided. The seven endpoints of payment-service under `/merchants/{merchantId}/api-keys`, `/checkout/sessions` and `/payment/checkout` came with the checkout sessions. `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` read the API key of the merchant from the header `Authorization: Bearer <key>`. `POST /checkout/sessions` with an `orderId` the merchant already used answers that session as it is, `EXPIRED` included, when `amount`, `orderName` and `returnUrl` are the same, and 409 `ORDER_ID_REUSED` when any of them differs. The three endpoints `GET /merchants/{merchantId}/payments`, `.../payments/summary` and `.../payouts` came with the reads of a merchant, and `GET /merchants/{merchantId}/changes` with the history of its terms. They and `GET /merchants/{merchantId}` answer the merchant that sends its own API key as `Authorization: Bearer <key>`, the member that the customer site signed in as that merchant, and staff, and refuse any other merchant, see decision 0064. `GET /merchants/{merchantId}/changes` names the staff member of a change only to staff, see decision 0066. `GET /memberships/pending-accounts` and `POST /memberships/pending-accounts/{membershipId}/check-again` came with the sign-ups that stop before the account is confirmed, which only staff reach, and were added by hand. `POST /settlement/payout-stop/lift` takes `reasonCode` and `reference` besides `reason`, like the stop it lifts, and refuses a lift without a known `reasonCode` with 400 `REVIEW_REASON_CODE_UNKNOWN`. The answers of the payout stop carry the `liftReasonCode` and `liftReference` of the lift. `GET /merchants/{merchantId}/reconciliation` came with the reconciliation of each merchant and answers the same callers. The other three endpoints of that reconciliation, `GET /ledger/merchants` of money-service, which only payment-service calls and the gateway does not route, and `GET /settlement/merchant-reconciliation` and `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` of payment-service, which only staff reach, were added by hand with it, and so were `GET` and `PUT /settlement/merchant-reconciliation/schedule` and `GET /settlement/merchant-reconciliation/schedule/changes`, the schedule of that reconciliation that staff read and a settlement manager changes, see decision 0068. Every endpoint under `/settlement/` of payment-service is reached through the settlement site only, where the gateway checks the role and the groups of the view of each route, see decision 0075. `POST /settlement/payouts/{payoutId}/acknowledge-closed-but-paid`, the state `CLOSED_BUT_PAID` and the field `outcome` of a payout came with the payouts the bank pays after a person closed them as not paid, see decision 0067. `GET /memberships/{membershipId}/changes`, `GET /banking/account/{membershipId}/changes` and `GET /merchants/{merchantId}/api-key-changes` came with the records of who changed a member, a bank account and an API key, and name the staff member only to staff, see decision 0069. `GET /banking/account/{membershipId}/changes` shows only the last four characters of an account number after `****`, and `****` alone for a number of four characters or fewer, to staff and to the member alike. A row whose `changedBy` is `SYSTEM` names in `service` the workload that made the change, and `service` is null on every other row. Every service of JayPay names itself in the header `X-JayPay-Service` on each call it makes to another, and both gateways remove that header from what they receive. A request from inside the network to `POST /memberships` or `POST /banking/account/register` that sends neither `X-JayPay-Staff` nor `X-JayPay-Customer-Site` must name its service in `X-JayPay-Service`, or it is refused with 403 `SERVICE_NOT_NAMED`. With them `PUT /memberships/{membershipId}`, the registration of a bank account and the creating and revoking of an API key read `reasonCode`, `reason` and `reference` and the staff member from `X-JayPay-Staff`, which staff must send, while the member itself through the customer site sends none of them. The refunds added seven endpoints by hand: `POST /ledger/refunds` of money-service, which only payment-service called and which 0.22.0 removed for [`POST /ledger/refund-decisions`](#post-ledgerrefund-decisions), and `POST` and `GET /payments/{paymentId}/refunds`, `GET /merchants/{merchantId}/refunds`, `GET /settlement/refunds` and the two actions under `/settlement/refunds/{refundId}` of payment-service. `POST /payments/{paymentId}/refunds` requires the header `Idempotency-Key`, and it and `GET /payments/{paymentId}/refunds` answer the merchant of the payment with its API key and staff with `X-JayPay-Staff`, see decision 0070. `GET /merchants/{merchantId}/payments` and `.../payments/summary` added the refund fields. Paying out after a refund added `GET /settlement/negative-balances` of payment-service by hand, which only staff reach, the field `offset` of `POST /ledger/payouts`, `afterPayout` of that request and of every refund, `receivable` of `GET /ledger/merchants` and of the summary of a merchant, `merchantReceivables` of the reconciliation of the ledger, and `size` and `before` of `GET /payments/{paymentId}/refunds`, see decision 0072. A list answers its newest rows first, at most `size`, 50 when it is not sent and 200 at most, and `nextBefore` is the `before` of the next page, or null on the last page. `from` and `to` are instants, `from` included and `to` not, and both are compared with `requestedAt`. The webhooks to merchants added ten endpoints of payment-service by hand: the three actions and the two reads under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries`, the resend of a delivery there, `GET /merchants/{merchantId}/statement`, which answers the same callers as the reads of a merchant with the scope `READ` of a key, and `GET /settlement/webhook-deliveries` and its resend, which only staff reach. The endpoints under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries` answer the merchant with an API key of the scope `WEBHOOK`, the member that the customer site signed in as that merchant, and staff. `signingSecret` is in the answer to the registration and to the rotation only, see decision 0074. The merchant console added `GET /merchants/{merchantId}/statistics` by hand, the fields `grossFees`, `payments`, `failed`, `waitingForPayout`, `timedPayouts` and `secondsToPayout` of the summary of a merchant, and the member that the customer site signed in as the merchant as a caller of `POST /payments/{paymentId}/refunds`, whose refund names `MEMBER` in `requesterKind`, see decision 0078. The approval by amount added eighteen endpoints by hand, see decision 0077: `GET {prefix}/approvals` and `POST {prefix}/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` of money-service under `/money`, remittance-service under `/remittance` and payment-service under `/settlement`, which only staff reach, `POST /ledger/adjustments` of money-service, which only staff reach, and `POST /ledger/staff-alone-actions` and `POST /ledger/bank-claims/answer` of money-service, which only remittance-service and payment-service call and the gateway does not route. It added `aheadOfBank` to `POST /money/refund` and `adjustments`, `paidAheadOfBank`, `bankClaims` and `bankClaimsDifference` to `GET /ledger/reconciliation`. Each action it gates, the closings and the refund of a remittance, the closings of a payout, the resolution of a top-up and an adjustment, answers 202 with the approval request instead of its own body when it waits for approval. `POST /payment/finish-settlement` settles a paid payment only when its last payout moved money at the bank and refuses any other paid payment with 409 `PAYOUT_NOT_PAID`, or with 409 `REFUND_IN_PROGRESS` when no payout started and a refund of it is open or it is refunded in full. `POST /banking/firmbanking/void` and `POST /banking/firmbanking/close-as-not-paid` read `reasonCode`, `reason` and `reference` and the staff member from the field `staff` of the body when a person closes the transfer, because only the gateway may send `X-JayPay-Staff`, and keep who closed it in `bank_transfer_closing` in the transaction that closes it. A void without `staff` must name its service in `X-JayPay-Service`, or it is refused with 403 `SERVICE_NOT_NAMED`, and a close as not paid without `staff`, or with a `staff` that is blank or longer than 200 characters, is refused with 403 `STAFF_NOT_NAMED`. The reports of the settlement site added five endpoints of payment-service by hand, which only staff reach: `GET /settlement/reports/copies` and `GET /settlement/reports/sales`, `/settlement-times`, `/payables` and `/failed-payments`. They answer from copies that a ClickHouse makes from PostgreSQL every minute, each with `copiedAt`, `ageSeconds` and `state`, and answer 503 `COPY_NOT_READY` or `READ_MODEL_NOT_ANSWERING` without them, see decision 0088. The eleven `GET` endpoints of the exports, the ten paths that end in `/export` and `GET /settlement/exports`, came with the exports of the settlement site. An export answers 400 `EXPORT_TOO_LARGE` with `rows` and `limit` when its filter selects more than 50,000 rows, and 403 `STAFF_NOT_NAMED` to a call that names no staff member. `POST /remittance/reviews/{remittanceId}/close-refused-refund`, the fields `refundRefusal` and `refundRefusedAt` and the reason `REFUND_REFUSED` of `GET /remittance/reviews`, the value `LEDGER` of `decidedBy` and the remittance status `REFUND_CLOSED` came with the closing of a refund the ledger refuses. The gateway routes them: the three of the keys on the customer site for the signed-in merchant, the list and the revocation on the admin console too, the two under `/payment/checkout` on the customer site behind the customer token, and the two under `/checkout/sessions` on the origin of the customer site without a token check. `size` and `before` of `GET /settlement/payouts` and `GET /settlement/refunds` came with the paging of the settlement site. Both answer the newest rows of the status first, 50 unless `size` asks for 1 to 200, as `payouts` or `refunds`, with `nextBefore` for the next page. `GET /settlement/payout-stop/merchants` pages the same way, the newest stop first, with `stops` and `nextBefore`. Every payout stop carries its `stopId`.

| Service | Method | Path |
| --- | --- | --- |
| banking-service | GET | `/banking/account/{membershipId}` |
| banking-service | GET | `/banking/account/{membershipId}/changes` |
| banking-service | GET | `/banking/statement-reconciliation/differences` |
| banking-service | GET | `/banking/statement-reconciliation/differences/{differenceId}/changes` |
| banking-service | GET | `/banking/old-payout-sender/closure` |
| banking-service | GET | `/banking/old-payout-sender/transfers` |
| banking-service | GET | `/banking/payout-accounts/{merchantId}` |
| banking-service | GET | `/banking/payout-batches/{batchId}/cancel-requests` |
| banking-service | GET | `/banking/jobs` |
| banking-service | GET | `/banking/jobs/{name}` |
| banking-service | GET | `/banking/jobs/{name}/changes` |
| banking-service | GET | `/banking/statement-reconciliation/balance` |
| banking-service | GET | `/banking/statement-reconciliation/issues` |
| banking-service | GET | `/banking/statement-reconciliation/runs` |
| banking-service | GET | `/banking/statement-reconciliation/statements/{day}` |
| banking-service | GET | `/banking/statement-reconciliation/statements/{day}/in-force` |
| banking-service | GET | `/banking/statement-reconciliation/statements/{day}/in-force/lines` |
| banking-service | POST | `/banking/account/register` |
| banking-service | POST | `/banking/firmbanking/close-as-not-paid` |
| banking-service | POST | `/banking/firmbanking/inquire` |
| banking-service | POST | `/banking/firmbanking/recharge` |
| banking-service | POST | `/banking/firmbanking/recharge/rollback` |
| banking-service | POST | `/banking/firmbanking/request` |
| banking-service | POST | `/banking/firmbanking/void` |
| banking-service | POST | `/banking/old-payout-sender/closure` |
| banking-service | POST | `/banking/payout-accounts/{merchantId}/designation` |
| banking-service | POST | `/banking/payout-accounts/{merchantId}/designation/preview` |
| banking-service | PUT | `/banking/payout-accounts/{merchantId}` |
| banking-service | POST | `/banking/payout-batches/prepare` |
| banking-service | POST | `/banking/jobs/{name}/pause` |
| banking-service | POST | `/banking/jobs/{name}/resume` |
| banking-service | POST | `/banking/jobs/{name}/run-now` |
| banking-service | POST | `/banking/payout-batches/inquire` |
| banking-service | POST | `/banking/payout-batches/{batchId}/cancel-requests` |
| banking-service | POST | `/banking/info` |
| banking-service | POST | `/banking/statement-reconciliation/differences/{differenceId}/investigate` |
| banking-service | POST | `/banking/statement-reconciliation/differences/{differenceId}/resolve` |
| event-flow-service | GET | `/flows` |
| event-flow-service | GET | `/flows/parked-records` |
| event-flow-service | POST | `/flows/parked-records/{topic}/{partition}/{offset}/close` |
| event-flow-service | POST | `/flows/parked-records/{topic}/{partition}/{offset}/process-again` |
| event-flow-service | GET | `/flows/{flowType}/{flowId}` |
| membership-service | GET | `/memberships` |
| membership-service | GET | `/memberships/address/{addressName}` |
| membership-service | GET | `/memberships/members-of-before/bank-account-checks` |
| membership-service | GET | `/memberships/merchants` |
| membership-service | GET | `/memberships/pending-accounts` |
| membership-service | GET | `/memberships/{membershipId}` |
| membership-service | GET | `/memberships/{membershipId}/changes` |
| membership-service | GET | `/memberships/{membershipId}/name` |
| membership-service | POST | `/memberships` |
| membership-service | POST | `/memberships/members-of-before/bank-account-checks` |
| membership-service | POST | `/memberships/pending-accounts/{membershipId}/check-again` |
| membership-service | PUT | `/memberships/{membershipId}` |
| membership-service | PUT | `/memberships/{membershipId}/confirmed-bank-account` |
| money-aggregation-service | POST | `/money/aggregation/get-money-sum-by-address` |
| money-query-service | GET | `/money/query/get-money-sum-by-address/{address}` |
| money-query-service | GET | `/money/query/jobs` |
| money-query-service | GET | `/money/query/jobs/{name}` |
| money-query-service | GET | `/money/query/jobs/{name}/changes` |
| money-query-service | POST | `/money/query/jobs/{name}/pause` |
| money-query-service | POST | `/money/query/jobs/{name}/resume` |
| money-query-service | POST | `/money/query/jobs/{name}/run-now` |
| money-query-service | GET | `/money/query/parked-records` |
| money-query-service | POST | `/money/query/parked-records/{topic}/{partition}/{offset}/close` |
| money-query-service | POST | `/money/query/parked-records/{topic}/{partition}/{offset}/process-again` |
| money-query-service | GET | `/money/query/recharges-waiting-for-address` |
| money-query-service | POST | `/money/query/recharges-waiting-for-address/{messageId}/close` |
| money-service | GET | `/ledger/bank-balance/comparisons` |
| money-service | GET | `/ledger/bank-balance/differences` |
| money-service | GET | `/ledger/bank-balance/differences/{differenceId}/changes` |
| money-service | GET | `/ledger/clearing/direct-top-ups` |
| money-service | GET | `/ledger/commands/{scope}/{businessId}` |
| money-service | GET | `/ledger/entries-not-posted` |
| money-service | GET | `/ledger/merchants` |
| money-service | GET | `/ledger/new-top-up-entries` |
| money-service | GET | `/ledger/open-holds` |
| money-service | GET | `/ledger/payout-control` |
| money-service | GET | `/ledger/payout-control/commands/{commandKey}` |
| money-service | GET | `/ledger/payout-progress/batches` |
| money-service | GET | `/ledger/payout-progress/batches/{batchId}` |
| money-service | GET | `/ledger/payout-progress/batches/{batchId}/holds` |
| money-service | GET | `/ledger/payout-progress/batches/{batchId}/payments` |
| money-service | GET | `/ledger/payout-progress/batches/{batchId}/rechecks` |
| money-service | GET | `/ledger/open-items` |
| money-service | GET | `/ledger/holds/{holdKey}` |
| money-service | GET | `/ledger/payment-entries` |
| money-service | GET | `/ledger/reconciliation` |
| money-service | GET | `/ledger/reconciliation/runs` |
| money-service | GET | `/ledger/reconciliation/runs/{runId}` |
| money-service | GET | `/ledger/request-ids/{requestId}` |
| money-service | GET | `/ledger/top-up-entries` |
| money-service | GET | `/ledger/top-ups` |
| money-service | GET | `/ledger/top-ups/{requestId}` |
| money-service | GET | `/money/approvals` |
| money-service | GET | `/money/jobs` |
| money-service | GET | `/money/jobs/{name}` |
| money-service | GET | `/money/jobs/{name}/changes` |
| money-service | POST | `/ledger/adjustment-requests` |
| money-service | POST | `/ledger/account-balances/recount` |
| money-service | POST | `/ledger/bank-claims/answer` |
| money-service | POST | `/ledger/bank-claims/paid-twice` |
| money-service | POST | `/ledger/bank-claims/recover` |
| money-service | POST | `/ledger/clearing/direct-top-ups/{requestId}/settle` |
| money-service | POST | `/ledger/entries-not-posted/{defectId}/close` |
| money-service | POST | `/ledger/holds` |
| money-service | POST | `/ledger/holds/{holdKey}/capture` |
| money-service | POST | `/ledger/holds/{holdKey}/release` |
| money-service | POST | `/ledger/payment-records` |
| money-service | POST | `/ledger/payout-blocks` |
| money-service | POST | `/ledger/payout-blocks/{blockId}/lift` |
| money-service | POST | `/ledger/payout-blocks/{blockId}/lift-by-reconciliation` |
| money-service | POST | `/ledger/bank-balance/differences/{differenceId}/investigate` |
| money-service | POST | `/ledger/bank-balance/differences/{differenceId}/resolve` |
| money-service | POST | `/ledger/open-holds/{holdKey}/release` |
| money-service | POST | `/ledger/payout-batches` |
| money-service | POST | `/ledger/payout-batches/dispatch-grants` |
| money-service | POST | `/ledger/payout-batches/evidence` |
| money-service | POST | `/ledger/payout-batches/handovers` |
| money-service | POST | `/ledger/payout-batches/payouts` |
| money-service | POST | `/ledger/payout-batches/readiness` |
| money-service | GET | `/ledger/payout-batches/recorded/{paymentId}` |
| money-service | POST | `/ledger/payout-progress/batches/{batchId}/hold-release` |
| money-service | POST | `/ledger/payout-progress/batches/{batchId}/recheck` |
| money-service | GET | `/ledger/payout-batches/{batchId}` |
| money-service | POST | `/ledger/payouts` |
| money-service | POST | `/ledger/payouts/confirm` |
| money-service | POST | `/ledger/payouts/cancellations` |
| money-service | POST | `/ledger/payouts/dispatch-grants` |
| money-service | POST | `/ledger/payouts/evidence-holds` |
| money-service | POST | `/ledger/payouts/movements` |
| money-service | POST | `/ledger/payouts/outcome` |
| money-service | POST | `/ledger/payouts/returns` |
| money-service | GET | `/ledger/payouts/single-grant-closure` |
| money-service | POST | `/ledger/payouts/single-grant-closure` |
| money-service | POST | `/ledger/refund-decisions` |
| money-service | POST | `/ledger/refund-records` |
| money-service | POST | `/ledger/refunds/void` |
| money-service | POST | `/ledger/staff-alone-actions` |
| money-service | POST | `/ledger/top-up-entries-by-request-id` |
| money-service | POST | `/ledger/top-up-records` |
| money-service | POST | `/ledger/top-ups/{requestId}/claim` |
| money-service | POST | `/ledger/top-ups/{requestId}/credit` |
| money-service | POST | `/ledger/top-ups/{requestId}/hold` |
| money-service | POST | `/ledger/top-ups/{requestId}/release` |
| money-service | POST | `/ledger/top-ups/{requestId}/void` |
| money-service | POST | `/ledger/transfers/confirm` |
| money-service | POST | `/ledger/wallets/reserved/recount` |
| money-service | POST | `/money/approvals/{approvalId}/approve` |
| money-service | POST | `/money/approvals/{approvalId}/approve-as-admin` |
| money-service | POST | `/money/approvals/{approvalId}/cancel` |
| money-service | POST | `/money/approvals/{approvalId}/refuse` |
| money-service | POST | `/money/create-member-money` |
| money-service | POST | `/money/decrease` |
| money-service | POST | `/money/decrease/void` |
| money-service | POST | `/money/increase` |
| money-service | POST | `/money/increase/void` |
| money-service | POST | `/money/jobs/{name}/pause` |
| money-service | POST | `/money/jobs/{name}/resume` |
| money-service | POST | `/money/jobs/{name}/run-now` |
| money-service | POST | `/money/member-money` |
| money-service | POST | `/money/refund` |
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
| payment-service | GET | `/payment/jobs` |
| payment-service | GET | `/payment/jobs/{name}` |
| payment-service | GET | `/payment/jobs/{name}/changes` |
| payment-service | GET | `/payment/ledger-findings` |
| payment-service | GET | `/payment/ledger-findings/{findingId}/actions` |
| payment-service | GET | `/payment/ledger-passes` |
| payment-service | GET | `/payment/normal-status` |
| payment-service | GET | `/payment/old-payouts/closure` |
| payment-service | GET | `/payment/old-payouts/forecast` |
| payment-service | GET | `/payment/old-payouts/preview` |
| payment-service | GET | `/payment/payout-accounts/preview` |
| payment-service | GET | `/payment/payout-progress/batches` |
| payment-service | GET | `/payment/payout-progress/waits` |
| payment-service | GET | `/payment/reviews` |
| payment-service | GET | `/payments/{paymentId}/refunds` |
| payment-service | GET | `/settlement/payout-authority` |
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
| payment-service | GET | `/settlement/reports/by-domain` |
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
| payment-service | POST | `/payment/jobs/{name}/pause` |
| payment-service | POST | `/payment/jobs/{name}/resume` |
| payment-service | POST | `/payment/jobs/{name}/run-now` |
| payment-service | POST | `/payment/ledger-findings/{findingId}/accept` |
| payment-service | POST | `/payment/ledger-findings/{findingId}/withdraw` |
| payment-service | POST | `/payment/old-payouts/closure` |
| payment-service | POST | `/payment/old-payouts/{paymentId}/handover` |
| payment-service | POST | `/payment/payout-accounts/seed` |
| payment-service | POST | `/payment/request` |
| payment-service | POST | `/payment/reviews/{paymentId}/close` |
| payment-service | POST | `/payment/reviews/{paymentId}/retry` |
| payment-service | POST | `/payments/{paymentId}/refunds` |
| payment-service | POST | `/settlement/approvals/{approvalId}/approve` |
| payment-service | POST | `/settlement/approvals/{approvalId}/approve-as-admin` |
| payment-service | POST | `/settlement/approvals/{approvalId}/cancel` |
| payment-service | POST | `/settlement/approvals/{approvalId}/refuse` |
| payment-service | POST | `/settlement/merchant-reconciliation/{merchantId}/reconcile-again` |
| payment-service | POST | `/settlement/payout-authority/adoption` |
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
| payment-service | PUT | `/merchants/{merchantId}/admission` |
| payment-service | PUT | `/merchants/{merchantId}/payout-account` |
| payment-service | PUT | `/merchants/{merchantId}/refund-controls` |
| payment-service | PUT | `/settlement/merchant-reconciliation/schedule` |
| remittance-service | GET | `/remittance/approvals` |
| remittance-service | GET | `/remittance/ledger-findings` |
| remittance-service | GET | `/remittance/ledger-findings/{findingId}/actions` |
| remittance-service | GET | `/remittance/ledger-passes` |
| remittance-service | GET | `/remittance/reviews` |
| remittance-service | GET | `/remittance/{membershipId}` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/approve` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/approve-as-admin` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/cancel` |
| remittance-service | POST | `/remittance/approvals/{approvalId}/refuse` |
| remittance-service | POST | `/remittance/ledger-findings/{findingId}/accept` |
| remittance-service | POST | `/remittance/ledger-findings/{findingId}/withdraw` |
| remittance-service | POST | `/remittance/request` |
| remittance-service | POST | `/remittance/transfer-proof` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-not-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-refused-refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/confirm-bank-mismatch` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/retry` |
| wallet-service | GET | `/money/top-ups/{membershipId}` |
| wallet-service | GET | `/wallet/approvals` |
| wallet-service | GET | `/wallet/jobs` |
| wallet-service | GET | `/wallet/jobs/{name}` |
| wallet-service | GET | `/wallet/jobs/{name}/changes` |
| wallet-service | GET | `/wallet/ledger-findings` |
| wallet-service | GET | `/wallet/ledger-findings/{findingId}/actions` |
| wallet-service | GET | `/wallet/ledger-passes` |
| wallet-service | GET | `/wallet/parked-records` |
| wallet-service | GET | `/wallet/reviews` |
| wallet-service | GET | `/wallet/reviews/{requestId}` |
| wallet-service | POST | `/money/increase-eda` |
| wallet-service | POST | `/wallet/approvals/{approvalId}/approve` |
| wallet-service | POST | `/wallet/approvals/{approvalId}/approve-as-admin` |
| wallet-service | POST | `/wallet/approvals/{approvalId}/cancel` |
| wallet-service | POST | `/wallet/approvals/{approvalId}/refuse` |
| wallet-service | POST | `/wallet/jobs/{name}/pause` |
| wallet-service | POST | `/wallet/jobs/{name}/resume` |
| wallet-service | POST | `/wallet/jobs/{name}/run-now` |
| wallet-service | POST | `/wallet/ledger-findings/{findingId}/accept` |
| wallet-service | POST | `/wallet/ledger-findings/{findingId}/withdraw` |
| wallet-service | POST | `/wallet/parked-records/{topic}/{partition}/{offset}/close` |
| wallet-service | POST | `/wallet/parked-records/{topic}/{partition}/{offset}/process-again` |
| wallet-service | POST | `/wallet/reviews/{requestId}/ask-again` |
| wallet-service | POST | `/wallet/reviews/{requestId}/resolve` |
| wallet-service | POST | `/wallet/top-ups` |

159 endpoints.

## banking-service

### GET `/banking/account/{membershipId}`

`GET /banking/account/{membershipId}` returns the current account of a member: the registration that the last row of `bank_account_change` of the member names as `account_after`. Every instance answers the same account, whatever ids the instances gave their registrations. It answers 404 `BANK_ACCOUNT_NOT_FOUND` when the member has no change record, or when that registration is not valid or is the company account of JayPay, and never an earlier registration in its place. The top-up, the settlement and the payout of the old sender read this account. A [batch](#post-bankingpayout-batchesprepare) does not. `changeId` is the number of that last row. A caller that changes the account sends it back as `expectedChangeId` of [`POST /banking/account/register`](#post-bankingaccountregister). It grows with every change of a member and is negative for a member whose only row a migration wrote for an account registered before the rows were kept. Decisions [0278](decisions/0278-banking-service-chooses-the-account-of-a-payout.md) and [0296](decisions/0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md).

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `aggregateIdentifier` | `string` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `changeId` | `int64` |
| `linkedStatusIsValid` | `boolean` |
| `membershipId` | `string` |
| `registeredBankAccountId` | `string` |

### GET `/banking/account/{membershipId}/changes`

`GET /banking/account/{membershipId}/changes` lists the registrations of a member newest first, a page at a time as `GET /memberships/{membershipId}/changes` does, each with `accountBefore`, null for the first, and `accountAfter`, the account as `GET /banking/account/{membershipId}` answers it without `membershipId` and with only the last four characters of its number after `****`. `staff` is null unless the admin console asks, and the customer site reads only its own member.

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

### GET `/banking/jobs`

`GET /banking/jobs` lists the scheduled jobs of banking-service, which is one: `tell-of-confirmed-bank-accounts`. Each run tells membership-service, with [`PUT /memberships/{membershipId}/confirmed-bank-account`](#put-membershipsmembershipidconfirmed-bank-account), of every member who registered a bank account in the last 24 hours and whose current account is valid, decision [0280](decisions/0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md). Its `periodSeconds` is 600 and its `offsetSeconds` 0: one run in each 10 minutes, which the service starts itself. The answer has the fields of [`GET /wallet/jobs`](#get-walletjobs). `openRun` is the row of `scheduled_job_run` without an end.

Request body: none

### GET `/banking/jobs/{name}`

`GET /banking/jobs/{name}` answers one scheduled job with what it does at `readAt`, with the fields, the states and the errors of [`GET /wallet/jobs/{name}`](#get-walletjobsname).

Request body: none

### GET `/banking/jobs/{name}/changes`

`GET /banking/jobs/{name}/changes` lists what staff did to the job, newest first, as [`GET /wallet/jobs/{name}/changes`](#get-walletjobsnamechanges) does, with the same pages and errors.

Request body: none

### GET `/banking/old-payout-sender/closure`

`GET /banking/old-payout-sender/closure` says whether [the old payout sender is closed](flow-states.md#the-closure-of-the-old-payout-sender), by whom and when. It changes nothing. Only payment-service with a proven identity reads it, for [the closure of the old payouts](#get-paymentold-payoutsclosure). Every other caller gets 403, the staff and a caller that only names itself too, and the gateway does not route it. When the database could not be read the answer is 500.

- `closed` false comes alone: the old sender is open.
- With `closed` true come the values of the row: when it was closed, the staff member, the reason code, the reference and the service that asked. `refused` counts the payouts of the old sender that were turned away since, and `lastRefusedAt` and `lastRefusedRequestId` name the last of them, null when none was.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `closed` | `boolean` |
| `closedAt` | `instant` |
| `reasonCode` | `string` |
| `reference` | `string or null` |
| `service` | `string` |
| `staff` | `string` |
| `lastRefusedAt` | `instant or null` |
| `lastRefusedRequestId` | `string or null` |
| `refused` | `int64` |

### GET `/banking/old-payout-sender/transfers`

`GET /banking/old-payout-sender/transfers?requestId=<id>&requestId=<id>` says what the record of banking-service and the bank together prove about transfers of the old payout sender, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). It changes nothing: unlike [the inquiry](#post-bankingfirmbankinginquire) it cancels no transfer and writes no answer. For the staff and for payment-service, the one service the list of callers names for it, so another service gets 403 `CALLER_NOT_ALLOWED` where the identity of a caller is proven. A member gets 403 `OLD_TRANSFERS_NOT_FOR_A_MEMBER`. The admin console routes it for the role `admin`. 1 to 100 `requestId`, each well formed and starting with `settlement-`, and no other parameter, otherwise 400 `INVALID_OLD_TRANSFERS_ASKED`. When the database could not be read the answer is 500.

- `closed` is whether [the old sender is closed](flow-states.md#the-closure-of-the-old-payout-sender). It is read in one snapshot with the records, and the bank is asked after that.
- `transfers` has one entry for each `requestId`, in the order asked. `kept` is the status of the row of `bank_transfer` and null without a row. `bank` is what the bank answered, `LANDED`, `STILL_PROCESSING`, `REFUSED`, `REFUSED_BUT_MOVED`, `CANCELLED` or `NEVER_RECEIVED`, and null when it did not answer in time.
- `proved` is `MOVED` when the row is `SUCCEEDED` or `REFUSED_BUT_MOVED` and the bank says the money moved. It is `NOT_SENT` only when the old sender is closed, the row is `FAILED`, `CANCELLED` or missing, and the bank says it never received the transfer, cancelled it, or refused it without moving money. Everything else is `NOTHING`: an open sender, a `PENDING` row, a transfer the bank still processes, a bank that did not answer, and a record and a bank that disagree.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `requestId` | `list of string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `closed` | `boolean` |
| `transfers` | `array` |
| `transfers[].bank` | `string or null` |
| `transfers[].kept` | `string or null` |
| `transfers[].proved` | `string` |
| `transfers[].requestId` | `string` |

### GET `/banking/statement-reconciliation/balance`

`GET /banking/statement-reconciliation/balance?after=<day>` answers the first day after `after` with the closing balance of its revision in force and what explains the gap to the transfers, or names why it has none. Only money-service calls it.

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

`GET /banking/statement-reconciliation/differences` lists the unresolved differences newest first, a page at a time, and every difference with `state=all`.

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

`GET /banking/statement-reconciliation/differences/{differenceId}/changes` lists every change of a difference newest first, naming the staff member only to staff.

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

### GET `/banking/statement-reconciliation/issues`

`GET /banking/statement-reconciliation/issues?from=<day>&to=<day>` lists the statements the bank says it issued for the days from `from` to `to`, both included: for each day the newest one it listed, oldest day first. banking-service keeps the list from another call to the bank than the statement itself, so a day in the list whose document is not in force is a statement that is missing or was corrected. A day the bank did not list is not in `issues`.

A day on which the bank contradicts what banking-service keeps is not in `issues` either. It is in `disagreements`, with one entry for each side that contradicts: `saidBy` is `LIST` for the list and `STATEMENT` for the statement itself, `kind` is what is wrong, as [the runbook](runbooks/statement-continuity.md#when-the-bank-disagrees-with-what-is-kept) explains, and `firstSeenAt` is since when that side has contradicted without a right answer in between. When the answer for one day uses the document of another day, both days are in `disagreements`. The entry is there until the bank gives a right answer. A caller must not take a day in `disagreements`, or one that is in neither, as confirmed.

Only money-service calls it, and any other caller gets 403 `CALLER_NOT_ALLOWED` where identities are proven.

`sequence` counts the statements the bank issued for the day, from 1. `digest` is the digest the bank gives of the statement, 64 lowercase hexadecimal digits, in the encoding of decision [0201](decisions/archive/0.22.0/0201-cash-matching-checks-the-expected-bank-statements.md) with the source `pretend-bank`, the currency `KRW` and `sequence` as the revision. `listedAt` is when banking-service began to ask the bank for the last list with this day in it. banking-service reads the list of the watched days, the last day due and `BANKING_STATEMENT_RECHECK_DAYS` before it, at least once a day, so a `listedAt` older than a day on one of them means that the bank did not answer or that its list could not be read. A day that is not watched any longer keeps its last `listedAt`. A missing, repeated or unreadable `from` or `to`, or a `from` after `to`, answers 400 `INVALID_DAY`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `from` | `date` | yes |
| `to` | `date` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `account` | `string` |
| `disagreements[].day` | `date` |
| `disagreements[].firstSeenAt` | `instant` |
| `disagreements[].kind` | `one of LIST_WITHOUT_OUR_STATEMENT, LIST_TAKES_BACK, STATEMENT_IS_OLDER, ONE_ISSUE_TWO_CONTENTS` |
| `disagreements[].saidBy` | `one of LIST, STATEMENT` |
| `issues[].closingBalance` | `int64` |
| `issues[].day` | `date` |
| `issues[].digest` | `string` |
| `issues[].document` | `string` |
| `issues[].listedAt` | `instant` |
| `issues[].sequence` | `int32` |

### GET `/banking/statement-reconciliation/runs`

`GET /banking/statement-reconciliation/runs` lists the reconciled days newest first, a page at a time, each with its outcome, attempts, counts, the revision it was reconciled with and the rechecks.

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

`GET /banking/statement-reconciliation/statements/{day}` lists the revisions of the statement of a day newest first, which one is in force, when each was received, and the lines added, removed or of another amount and the balances that moved from the revision before.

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

### GET `/banking/statement-reconciliation/statements/{day}/in-force`

`GET /banking/statement-reconciliation/statements/{day}/in-force` answers the statement in force of a day without its lines: its `revision`, whose content never changes, the document and the sequence the bank gave it, its balances, and the count and the separate credit and debit sums the bank sent beside its lines. The two sums are decimal strings, because each can be more than a balance holds. Only money-service calls it, and any other caller gets 403 `CALLER_NOT_ALLOWED` where identities are proven. A day without a statement, or whose statement in force was kept without a document, as banking-service 0.21.x keeps it, answers 404 `STATEMENT_NOT_FOUND`. A `day` that is not a day answers 400 `INVALID_DAY`.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `account` | `string` |
| `closingBalance` | `int64` |
| `controlCredits` | `string` |
| `controlDebits` | `string` |
| `day` | `date` |
| `document` | `string` |
| `lineCount` | `int64` |
| `openingBalance` | `int64` |
| `revision` | `int32` |
| `sequence` | `int32` |

### GET `/banking/statement-reconciliation/statements/{day}/in-force/lines`

`GET /banking/statement-reconciliation/statements/{day}/in-force/lines?revision=<revision>` lists the lines of the statement in force in the order of `transactionNumber`, a page at a time: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, which is null on the last page. `revision` is the one the statement in force names. The bank can give another content under the same document, so the document does not say that the pages belong together. When another revision is in force by then, the page answers 409 `STATEMENT_REPLACED`, so pages of two statements are never put together: read the statement in force again and start from its first page. No statement with a document answers 404 `STATEMENT_NOT_FOUND`, a missing, repeated or unreadable `revision` 400 `INVALID_REVISION`, another `size` or `after` 400 `INVALID_QUEUE_PAGE` and a `day` that is not a day 400 `INVALID_DAY`. Only money-service calls it, and any other caller gets 403 `CALLER_NOT_ALLOWED` where identities are proven.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `revision` | `int32` | yes |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `lines[].amount` | `int64` |
| `lines[].bookedAt` | `instant` |
| `lines[].requestId` | `string` |
| `lines[].transactionNumber` | `int64` |
| `nextAfter` | `string` |

### POST `/banking/account/register`

`POST /banking/account/register` registers a bank account for a member. It answers 400 `INVALID_MEMBERSHIP_ID` when `membershipId` is missing or no member number, and 400 `INVALID_BANK_ACCOUNT` when the bank name or the account number is missing or blank or names the company account of JayPay, each before it asks about the member. It answers 404 `MEMBERSHIP_NOT_FOUND` for a member that membership-service does not know and 503 `MEMBERSHIP_NOT_CONFIRMED` when the member could not be read. A member that is not valid is registered like any other, because the registration is what makes the member valid. Then it asks the bank about the account. It answers 400 `BANK_ACCOUNT_UNKNOWN_TO_THE_BANK` when the bank knows no such account, 400 `BANK_ACCOUNT_SUSPENDED` when the bank has suspended it, 400 `BANK_ACCOUNT_HOLDER_MISMATCH` when the bank says that someone else holds it, and 503 `BANK_ACCOUNT_NOT_CONFIRMED` when the bank did not answer, after which the same request is sent again. None of these registers anything.

After the account is stored, banking-service tells membership-service with [`PUT /memberships/{membershipId}/confirmed-bank-account`](#put-membershipsmembershipidconfirmed-bank-account) and reads the member again. It answers 200 with the account when the member is valid then, whatever the notice was answered, and 503 `MEMBER_NOT_VALID_YET` otherwise: the account is stored, the job [`tell-of-confirmed-bank-accounts`](#get-bankingjobs) tells membership-service again within about 10 minutes, and the same request sent again answers 200 once the member is valid. A request that names the [current account](#get-bankingaccountmembershipid) of the member stores nothing more and answers that account, whatever `expectedChangeId` it sends, so a repeat after a 503 or a lost answer adds no row. Decision [0280](decisions/0280-a-registration-tells-membership-service-and-a-job-tells-again-for-a-day.md).

A request for another account than the current one says which change of the account it saw: `expectedChangeId` is the `changeId` that [`GET /banking/account/{membershipId}`](#get-bankingaccountmembershipid) or the last registration answered, and it is left out or null by a member that has no change yet. Under the lock of the member, banking-service compares it with the number of the last row of `bank_account_change` of the member. When they are the same, or the member has no row and the request names none, the account changes. Otherwise it answers 409 `BANK_ACCOUNT_CHANGED` and changes nothing, so a request whose answer was lost does not undo a change that came after it. The body of the 409 has `error` and `message` as every refusal, `changeId` with the number of the last row, or null without one, and `account` with the current account as this route answers it, or null when the member has none that can be used. The caller shows that account and sends `changeId` with its next request. A request without the field from a caller of 0.22.0 is read as one that saw no change: it registers the first account of a member and is refused with the 409 for every later one. An `expectedChangeId` that is no whole number is refused with 400 before anything is asked.

Every account that becomes the current one is a new registration, also an account the member had before. Its `registeredBankAccountId` is greater than that of every other registration of the member, because 0.22.0 reads the greatest one as the current account. The bank name and the account number are stored without the spaces around them. Two account numbers that hold only digits, `-` and spaces are the same account when their digits are the same, zeros at the front included, so `110-123`, `110 123` and `110123` name one account and `0110-123` another. A number with any other character is compared as it is written. A request that names the current account in another such writing is answered with it as it is stored. The company account is refused in every such writing of its number. Bank names are compared as they are written. Decision [0296](decisions/0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md).

The bank and not the request says whether the account is valid. Only an account the bank confirmed is stored, so `linkedStatusIsValid` of a registration is `true`. `changeId` is the number of the change that made the account the current one. A field `valid` in the request, which the customer site of 0.22.0 sends, is not read.

Every registration writes a row to `bank_account_change` in its transaction, with the member, the id of the account it replaces, which is the `account_after` of the last change of the member, if any, and the id of the new one, so no account number is copied, and a trigger refuses every update and delete of the rows. The row names `MEMBER` for a request of the customer site, `STAFF` with the staff member of `X-JayPay-Staff`, a reason code and a reason, which a request of the admin console must send, or `SYSTEM` with `INSIDE_THE_NETWORK` and the calling service of `X-JayPay-Service` with `service_proof` `PROVEN` or `DECLARED` for a request from inside the network that names no person, which is refused with 403 `SERVICE_NOT_NAMED` when it names no service either. Decision [0069](decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md).

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `expectedChangeId` | `int64 or null` |
| `membershipId` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `aggregateIdentifier` | `string` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `changeId` | `int64` |
| `linkedStatusIsValid` | `boolean` |
| `membershipId` | `string` |
| `registeredBankAccountId` | `string` |

### POST `/banking/firmbanking/close-as-not-paid`

`POST /banking/firmbanking/close-as-not-paid` voids a request id as the void does, and when the bank does not answer the cancel marks the transfer closed as not paid by a person, so that it is never sent again.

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

`POST /banking/firmbanking/inquire` asks the bank about a request id without sending it, settles the row by the answer, and says what the bank answered.

`POST /banking/firmbanking/inquire` takes `requestId` and asks the bank what became of the transfer without sending it, decision [0062](decisions/archive/0.14.0/0062-banking-service-asks-the-bank-about-a-transfer-without-sending-it.md). It takes the lease of a `PENDING` row as a send does, without counting an ask, so an inquiry and a send of one transfer never run at once. The bank answers whether it received the request, its decision and whether the money moved, and one `UPDATE` on the row, only while the lease is still the one the inquiry took, stores the answer with `inquired_at` and `inquiry_answer`: `LANDED`, accepted and moved, settles `SUCCEEDED`; `REFUSED`, refused and not moved, settles `FAILED` with `failure_reason` `BANK_REFUSED` and the refusal; `REFUSED_BUT_MOVED` settles `REFUSED_BUT_MOVED` with the refusal, a final state that is never sent again; `STILL_PROCESSING`, accepted and not moved yet, leaves `PENDING`; and `NEVER_RECEIVED` settles `FAILED` with `failure_reason` `NEVER_RECEIVED`, which closes the request id in the same statement, because a send only takes a `PENDING` row. Before it stores `NEVER_RECEIVED`, the inquiry asks the bank to cancel the request id, so that a request still on its way after a send that got no answer is refused when it arrives, [#321](https://github.com/chrysaor/jaypay-rs/issues/321). It stores `NEVER_RECEIVED` when the bank answers cancelled, what the cancel answers when the request reached the bank in between, such as `LANDED`, and nothing when the bank does not answer the cancel, which gives the lease back and answers `BANK_DID_NOT_ANSWER`. The cancel writes no row to `bank_transfer_closing`, because no person and no other service asked to close the transfer: `inquired_at` and `inquiry_answer` record it. It answers 200 with `requestId`, `outcome`, `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage`, and with `moneyAmount`, the amount the transfer was recorded with, when a row has the id. money-service calls it too, before a review settles a top-up as charged, and takes the charge as moved only when `outcome` is `APPLIED` or `REFUSED_BUT_MOVED` and `moneyAmount` is the amount of the top-up, decision [0169](decisions/archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md). `outcome` is `APPLIED`, `REFUSED`, `REFUSED_BUT_MOVED`, `NEVER_RECEIVED` or `STILL_PROCESSING` after an answer of the bank; for a row that is already final it is the same name, or `VOIDED` for a `CANCELLED` row, without asking the bank. `BANK_DID_NOT_ANSWER` means that the bank did not answer within 30 seconds: nothing changed, the lease is given back and the inquiry can be sent again. `BEING_SENT` means that a send held the lease for the 5 seconds the inquiry waited, and `NO_TRANSFER` that no row has the id, which the inquiry does not store. payment-service calls it for its payouts since [#279](https://github.com/chrysaor/jaypay-rs/issues/279). The remittance and the top-up do not yet, [#280](https://github.com/chrysaor/jaypay-rs/issues/280), and the gateway does not route it.

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankDecision` | `one of ACCEPTED, REFUSED` |
| `moneyAmount` | `int64` |
| `moneyMoved` | `boolean` |
| `outcome` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, STILL_PROCESSING, VOIDED, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER` |
| `refusalCode` | `one of NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, LIMIT_EXCEEDED, HOLDER_MISMATCH, BANK_ERROR, OTHER` |
| `refusalMessage` | `string` |
| `requestId` | `string` |

### POST `/banking/firmbanking/recharge`

`POST /banking/firmbanking/recharge` takes `rechargeRequestId`, `fromBankName`, `fromBankAccountNumber` and `moneyAmount`, sends the charge of a top-up into the company account under `recharge-<rechargeRequestId>`, and answers the company account with `status` `0` when the bank confirmed it, `1` when the bank refused it or a rollback came first, and `2` when the bank did not answer. `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage` say what the bank answered, and are `null` while it has not. A charge an inquiry found refused although the money moved answers `status` `0` with `bankDecision` `REFUSED` and `moneyMoved` `true`, which money-service does not add to the balance, decision [0112](decisions/archive/0.17.0/0112-a-top-up-asks-the-bank-about-a-charge-it-did-not-confirm-and-one-refused-although-the-money-moved-waits-for-a-person.md). The same request sent again answers the stored result, and another charge under the same id answers 409 `REQUEST_ID_REUSED`. `rechargeRequestId` is 1 to 48 letters, digits, `-` or `_`, so that the refund id fits in 64. A new charge from the company account of JayPay answers 400 `INVALID_BANK_ACCOUNT` and stores nothing, because the company account is the receiving side.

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
| `bankDecision` | `one of ACCEPTED, REFUSED, null` |
| `moneyAmount` | `int64` |
| `moneyMoved` | `boolean, null` |
| `rechargeRequestId` | `string` |
| `refusalCode` | `string, null` |
| `refusalMessage` | `string, null` |
| `status` | `int32` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |

### POST `/banking/firmbanking/recharge/rollback`

`POST /banking/firmbanking/recharge/rollback` takes `rechargeRequestId`, sends the charge back under `recharge-<rechargeRequestId>-refund`, and answers `outcome` `FINISHED`, `UNCONFIRMED` or `REFUSED`.

Request body: `object`

| Field | Type |
| --- | --- |
| `rechargeRequestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of FINISHED, UNCONFIRMED, REFUSED` |
| `rechargeRequestId` | `string` |

### POST `/banking/jobs/{name}/pause`

`POST /banking/jobs/{name}/pause` keeps the job from starting a run until `until`. A run that is open ends `STOPPED` after the notice it is sending. While the job is paused a registration still tells membership-service itself, and a member whose notice was lost stays not valid until the job runs again or the registration is sent again. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/pause`](#post-walletjobsnamepause).

### POST `/banking/jobs/{name}/resume`

`POST /banking/jobs/{name}/resume` ends the pause of the job before its time and starts nothing. The run of the next slot tells of every registration of the last 24 hours, so a pause shorter than that loses none. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/resume`](#post-walletjobsnameresume).

### POST `/banking/jobs/{name}/run-now`

`POST /banking/jobs/{name}/run-now` asks for one run of the job outside its schedule, which the next look starts, a minute later at most. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/run-now`](#post-walletjobsnamerun-now).

### GET `/banking/payout-accounts/{merchantId}`

`GET /banking/payout-accounts/{merchantId}` answers the account a merchant is paid to. It and the three routes after it exist only with `BANKING_PAYOUT_ACCOUNTS`, which is off: without it each answers 404 with `error` `Not Found` and the `path`, which the customer site shows as payout accounts that are not open yet. The gateway opens the read and [the change](#put-bankingpayout-accountsmerchantid) to the customer site and none of the four to the staff, and has no route to the designation and its preview. The [batches of payouts](#post-bankingpayout-batchesprepare) go to this account, and the payouts of the old sender still go to the funding account. Decision [0296](decisions/0296-a-merchant-has-a-payout-account-of-its-own-checked-where-the-money-leaves.md).

It answers the merchant itself through the customer site, the staff through the admin console and payment-service with its proven name. Another member is refused with 403 `NOT_YOUR_MEMBERSHIP` and every other caller with 403 `PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED`. A merchant without a designation is 404 `PAYOUT_ACCOUNT_NOT_DESIGNATED`, and its [funding account](#get-bankingaccountmembershipid) is never answered in its place. `bankAccountNumber` shows the last four characters only, to everybody and also in a 409. `revision` counts the designations of the merchant from 1. `accountId` stays the same when the merchant comes back to an account. `eligibleAt` is the first moment a payout may leave to this account: 09:00 in the business time zone on the second Korean banking day after the day of `designatedAt`.

Response body: `object`

| Field | Type |
| --- | --- |
| `accountId` | `string` |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `bankName` | `string` |
| `designatedAt` | `string` |
| `eligibleAt` | `string` |
| `merchantId` | `string` |
| `revision` | `int64` |
| `source` | `one of ADMISSION, SEED, MERCHANT` |

### PUT `/banking/payout-accounts/{merchantId}`

`PUT /banking/payout-accounts/{merchantId}` changes the payout account of a merchant, and leaves the funding account of the member as it is.

- Only the merchant itself, signed in on the customer site, behind a gateway that proved its name. The staff, a service and a caller whose name is only declared get 403 `PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT`, and another member 403 `NOT_YOUR_MEMBERSHIP`, before anything is read.
- `bankCode` is the three digits of a bank in the list of banking-service. `bankAccountNumber` has a digit in it and at most 64 characters. An account number of digits, `-` and spaces is kept as its digits, zeros at the front included, and any other as it is written. Otherwise 400 `INVALID_PAYOUT_ACCOUNT`.
- `expectedRevision` is the `revision` the merchant saw. Under the lock of the merchant it has to be the last one, or 409 `PAYOUT_ACCOUNT_CHANGED` with the account of now in `payoutAccount`. A request that names the account of now is answered with it whatever revision it sends, and starts no new wait.
- The bank confirms the account and that the business number of the first designation holds it. A refusal answers as a [registration](#post-bankingaccountregister) does, and no answer is 503 `BANK_ACCOUNT_NOT_CONFIRMED`. The designation of before stays then, and nothing is applied later.
- 409 `PAYOUT_ACCOUNT_NOT_DESIGNATED` for a merchant without a first designation. 503 `BANK_HOLIDAYS_NOT_LISTED` when the wait reaches a year whose bank holidays this release does not list.
- 409 `OLD_PAYOUT_SENDER_NOT_CLOSED` while [the sender of one payout for each payment](flow-states.md#the-closure-of-the-old-payout-sender) is open. That sender pays to the funding account and does not wait, so no payout account changes before it is closed. The bank is not asked and nothing is written. The row of the closure is read again in the transaction that writes the revision, under the lock of the merchant. A request that names the account of now is still answered with it.

One real account of a merchant keeps one id, also when the merchant comes back to it, and every change is a new revision with a wait of its own.

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `expectedRevision` | `int64` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `bankName` | `string` |
| `designatedAt` | `string` |
| `eligibleAt` | `string` |
| `merchantId` | `string` |
| `revision` | `int64` |
| `source` | `one of ADMISSION, SEED, MERCHANT` |

### POST `/banking/old-payout-sender/closure`

`POST /banking/old-payout-sender/closure` closes [the old payout sender](flow-states.md#the-closure-of-the-old-payout-sender) for good, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). Only payment-service with a proven identity sends it, as the second step of [the closure of the old payouts](#post-paymentold-payoutsclosure), after the ledger closed the single grant. Every other caller gets 403, the staff and a caller that only names itself too, and the gateway does not route it.

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `staff` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- `runId` is the UUID of the run of the cutover. `staff`, `reasonCode` and `reason` are required and `reference` is optional. `staff` and `reference` are at most 200 characters, `reasonCode` 64 and `reason` 1000. A body that is not sent as JSON answers 415, and one with a field that is not listed 400. A blank required field and a `runId` that is no UUID answer 400 without a body. Nothing changed after any of them.
- The first request writes the row and waits for every booking of the old sender that is under way. Every later request writes nothing and is answered with the row of the first, also when another staff member sends it with another reason.
- The answer is 200 with `decision` `CLOSED` and the values of the row. banking-service does not read the stop of the payouts: the ledger refused before, when there was none.
- 500 when the row could not be written or read. The same request can be sent again.

Response body: `object`

| Field | Type |
| --- | --- |
| `closedAt` | `instant` |
| `reasonCode` | `string` |
| `reference` | `string or null` |
| `service` | `string` |
| `staff` | `string` |
| `decision` | `string` |

### POST `/banking/payout-accounts/{merchantId}/designation`

`POST /banking/payout-accounts/{merchantId}/designation` makes the first designation of a merchant. Only payment-service with its proven name, or 403 `PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED`. A merchant that has a designation keeps it. A request with the source `ADMISSION` or `SEED` is answered with it whatever it names, so a repeat and a second source change nothing. A request with the source `MERCHANT` is answered with it only when it names the same account. When it names another, the answer is 409 `PAYOUT_ACCOUNT_CHANGED` with the account of now in `payoutAccount`, because the account number of an answer is masked and the merchant could not see otherwise that the account it named was not kept. Both hold under the lock of the merchant, so of two first designations at once one is kept. `source` says why it is made: `ADMISSION`, `SEED` for a merchant of before, or `MERCHANT` when the merchant named the account itself, or 400 `INVALID_DESIGNATION_SOURCE`. The designation keeps who made it: the member number of the merchant for `MERCHANT`, as a change does, and `payment-service` for the other two. The account is named in one way, or 400 `INVALID_PAYOUT_ACCOUNT`: `accountRegistration`, the id of a [registration](#post-bankingaccountregister) of this member, or `bankCode` with `bankAccountNumber`. A registration is read by its id, so a later change of the funding account does not change what is designated. A registration of another member or of none is 404 `REGISTERED_ACCOUNT_NOT_FOUND`. A written bank name that is not known to mean one bank of the list is 409 `BANK_NAME_NOT_LISTED`, and nothing is guessed. The bank confirms the account for `holderBusinessNumber`, as in the `PUT`, and the number is kept with the designation for the changes after it. The first designation waits like every other.

No first designation is made while [the sender of one payout for each payment](flow-states.md#the-closure-of-the-old-payout-sender) is open, whatever the source: the answer is 409 `OLD_PAYOUT_SENDER_NOT_CLOSED`, the bank is not asked and nothing is written. The row of the closure is read again in the transaction that writes the designation. The same request designates after the closure, so the job of payment-service keeps its row open and asks again. A merchant that has a designation is answered as above also before the closure. The [preview](#post-bankingpayout-accountsmerchantiddesignationpreview) and the `GET` are not held back by the closure.

Request body: `object`

| Field | Type |
| --- | --- |
| `accountRegistration` | `string` |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `holderBusinessNumber` | `string` |
| `source` | `one of ADMISSION, SEED, MERCHANT` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `bankName` | `string` |
| `designatedAt` | `string` |
| `eligibleAt` | `string` |
| `merchantId` | `string` |
| `revision` | `int64` |
| `source` | `one of ADMISSION, SEED, MERCHANT` |

### POST `/banking/payout-accounts/{merchantId}/designation/preview`

`POST /banking/payout-accounts/{merchantId}/designation/preview` says what a first designation from the current [funding account](#get-bankingaccountmembershipid) of the merchant would do, and stores nothing. It takes the same decisions as the designation: the bank name, the account and its holder. Only payment-service with its proven name, or 403 `PAYOUT_ACCOUNT_CALLER_NOT_ALLOWED`. It exists with `BANKING_PAYOUT_ACCOUNTS` only.

`outcome` is `READY` with the registration in `accountRegistration`, `DESIGNATED` for a merchant that has a payout account, `NO_FUNDING_ACCOUNT`, or the error code the designation would answer, such as `BANK_NAME_NOT_LISTED` or `BANK_ACCOUNT_HOLDER_MISMATCH`. `BANK_ACCOUNT_NOT_CONFIRMED` says that the bank did not answer, not that the account is wrong.

Request body: `object`

| Field | Type |
| --- | --- |
| `holderBusinessNumber` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `accountRegistration` | `string or null` |
| `merchantId` | `string` |
| `outcome` | `string` |

### POST `/banking/payout-batches/prepare`

Sends one [batch of payouts](decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) of a merchant to the bank. Only a verified direct payment-service request is answered, and banking registers this route and [the inquiry](#post-bankingpayout-batchesinquire) only with `BANKING_PREPARE_PAYOUTS=true`. The body must fit in 4096 bytes and a field that is not listed gives 400.

| Field | Value |
| --- | --- |
| `batchId` | The UUID v7 the ledger gave the batch, in lowercase with hyphens |
| `merchantId` | The id of the merchant as a string |
| `payoutDay` | The day of the batch in the ledger, as `2027-01-14` |
| `amount` | 1 through 100000000000, which the [largest batch of a merchant](runbooks/payout-budget-limits.md#the-limits-of-a-batch) cannot exceed either. The limit of a transfer and of a top-up stays 10000000 |
| `currency` | `KRW` |
| `controlIncarnation` | The incarnation of the payout control, a UUID |
| `controlRevision` | The revision of the payout control the caller just read, above 0 |

Banking names the key of the batch itself, `payout-batch-{batchId}`, and chooses the account. It records the attempt if none exists, and binds it to the last revision of the [payout account](#get-bankingpayout-accountsmerchantid) of the merchant in the statement that inserts it. A merchant without a payout account gives 409 and no attempt, and its funding account is never taken in its place. So does an account to which the bank refused an earlier batch because no such account exists, because it is suspended or because its holder is another, until the merchant changes its payout account. A refusal for another reason leaves the account in use. The attempt keeps its account, its revision and its day, and a batch has at most one attempt. A repeat is the same request when the batch, the merchant, the payout day, the amount, the currency and the control incarnation agree with the attempt. The control revision is not compared.

When the key has a record at the bank, bank evidence other than `NEVER_RECEIVED` or a delivery, banking asks the simulated bank about the key as the inquiry does, and neither asks the ledger nor sends. Otherwise it checks, under the lock of the merchant that a change of the account takes too, whether the batch may leave now. The first line that applies decides:

| What it finds | What it does |
| --- | --- |
| The payout account has a later revision than the attempt, also when the merchant came back to the same account | Closes the batch as `NOT_SENT` |
| The payout day is over in the business time zone | Closes the batch as `NOT_SENT` |
| It is before `eligibleAt` of the account, before 09:00 or before the payout day, or today is no Korean banking day or a day this release does not list | Leaves the batch open. The next request looks again |
| None of these | Goes on |

A batch that goes on asks the ledger for a grant, with the control incarnation and revision of the request. Only with `BANKING_SIMULATE_PAYOUTS=true` does a grant book the transfer in the simulated bank, in the one transaction that finds, under the lock of the key, that the key still has none of those records and that the batch may still leave by the same check. A batch whose account or day changed while the ledger answered is closed there and not sent. That transaction writes the revision of the reservation, which the grant names, into the attempt and queues the evidence for the ledger.

A 202 with an empty body tells none of these apart: a booking, an inquiry, a batch that waits, one that was closed as not sent, a grant that was not used and a lost reply of the ledger all give it. A refusal of the ledger for a batch that has no record at the bank, a request that differs from the attempt and a key an ordinary transfer holds give 409. A refusal of the ledger only says not to send. If another instance sent the batch meanwhile, banking asks the bank about it and answers 202. So a 409 never says that the bank refused, and the inquiry goes on after it. A malformed request gives 400, an unverified caller 403 and a storage error 503. The same request can be sent again after every answer. See [0272](decisions/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md) and [0278](decisions/0278-banking-service-chooses-the-account-of-a-payout.md).

### POST `/banking/payout-batches/inquire`

The same switch and caller apply. The request contains only `batchId`. A batch that never went to the bank and whose account or day is over is closed as `NOT_SENT`, as in the preparation. For every other batch banking asks the bank about the key of the batch and records the answer when the answer or the code of its refusal differs from the last one recorded. An answer that proves a movement, a refusal or a cancellation queues its delivery to the ledger, and one that contradicts the evidence before it holds the batch. The inquiry cannot request a grant or send money, and once the ledger took the movement it no longer asks the bank. It gives 202 with an empty body, 404 for a batch without an attempt, 409 when the record of the bank is of another transfer or an ordinary transfer holds the key, and 400, 403 and 503 as above.

### POST `/banking/payout-batches/{batchId}/cancel-requests`

`POST /banking/payout-batches/{batchId}/cancel-requests` asks the bank to cancel the transfer of a batch under the key of the batch, for a transfer whose outcome the bank never proves. It is registered with the same switch as [the preparation](#post-bankingpayout-batchesprepare). An operator may send it through the gateway, and the Payout batches page of the admin console does. It needs `reasonCode` and `reason`, and takes `reference`, as [an action on a difference](#post-bankingstatement-reconciliationdifferencesdifferenceidinvestigate) does.

A cancel closes nothing and sends nothing. In one transaction, under the lock of the key that the preparation and the inquiry take, banking-service asks the simulated bank to cancel, records the answer as it records an answer to an inquiry, keeps the request in `payout_batch_cancel_request` with the staff member, the reason and the answer, and queues a `HOLD` with the cause `CANCEL_ASKED`. So a batch somebody asked to cancel is held whatever the bank answered. A hold keeps a refusal and a cancellation from being delivered, so such a batch never closes by itself as cancelled: it ends by a movement the bank proves, or when two people [close it](#post-ledgerpayout-progressbatchesbatchidhold-release).

The cancel is confirmed when all of these hold, and then the hold carries the number the bank gave the transfer as `cancelledNumber` of [the evidence](#post-ledgerpayout-batchesevidence):

- The answer to the last cancel is `CANCELLED` or `REFUSED`, and it is still the last answer the bank gave about the key. No answer, `STILL_PROCESSING`, `LANDED` and `REFUSED_BUT_MOVED` confirm nothing.
- The record of the bank under the key is this transfer, with its account and its amount, and shows no money moved. A key the bank never received confirms nothing, also when the bank answers that it will not accept the key any more, because that answer says nothing of a transfer the bank may hold under another record.
- No evidence of the batch says that money moved, no movement and no return is queued for the ledger, the bank has no return and no correction for the transfer, and no line of a statement names the key or the number.

banking-service looks at a batch with a cancel again every 30 seconds. When one of these stops holding, the state of the records has changed and the next hold goes out without `cancelledNumber`. When they hold again, the hold after that carries it again. The ledger reads the hold with the highest number, so the order in which the holds arrive and a repeat after a lost answer change nothing.

It answers 201 with the request that was kept. A second request is a second row and a second question to the bank, and the bank cancels a transfer once, so pressing twice leaves one hold while the records say the same. A request whose transaction did not commit left nothing at the bank either, since the simulated bank is in the same database. It answers 404 `PAYOUT_BATCH_NOT_FOUND` for a batch without an attempt, 409 `PAYOUT_BATCH_NOT_SENT` while nothing shows that the transfer reached the bank, because such a batch can still be sent and a cancel of its key would be a second way to end it, 409 `PAYOUT_BATCH_OUTCOME_PROVEN` when a movement is queued for the ledger or a refusal or a cancellation is and no hold stands in its way, 409 `PAYOUT_REQUEST_OF_ANOTHER_TRANSFER` when an ordinary transfer holds the key, 403 `STAFF_NOT_NAMED`, 400 `REVIEW_REASON_REQUIRED` and 503 when it is not known whether it was kept: send it again.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `batchId` | `string` | Yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `cancelId` | `string` |
| `batchId` | `string` |
| `answer` | `string` |
| `cancelledNumber` | `string` |
| `askedBy` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |
| `askedAt` | `string` |

`answer` is `CANCELLED`, `REFUSED`, `STILL_PROCESSING`, `LANDED`, `REFUSED_BUT_MOVED`, `NEVER_RECEIVED` or `NO_ANSWER`. `cancelledNumber` is null unless the cancel was confirmed when this request was kept.

### GET `/banking/payout-batches/{batchId}/cancel-requests`

`GET /banking/payout-batches/{batchId}/cancel-requests` lists the last 20 requests to cancel the transfer of a batch, the newest first, each as the request answers it, for staff of every role. `cancelledNumber` beside the list is the number under which the cancel is confirmed now, by the rules above read at this moment, and null when it is not. It answers 404 `PAYOUT_BATCH_NOT_FOUND` for a batch without an attempt.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `batchId` | `string` | Yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `cancelRequests` | `array` |
| `cancelledNumber` | `string` |

### POST `/banking/firmbanking/request`

With payout preparation enabled, only a verified direct remittance-service caller can request a transfer. For a new request, banking reads [the recorded debit](#post-remittancetransfer-proof) before taking the request lock. It checks `remittance-{remittanceId}-transfer`, the company account, the destination and the amount. Banking commits the approval, transfer and admission together. Missing or conflicting evidence leaves the outcome unresolved. A lost reply calls for inquiry with the original key. An earlier pending transfer cannot gain admission on a repeat.

`POST /banking/firmbanking/request` sends a bank transfer once per request id and returns its result. A new transfer to the company account of JayPay answers 400 `INVALID_BANK_ACCOUNT` and stores nothing, because the company account is the sending side. A request id that already has a transfer answers that transfer. Once [the sender of one payout for each payment is closed](flow-states.md#the-closure-of-the-old-payout-sender), a new request id that starts with `settlement-` answers 403 `OLD_PAYOUT_SENDER_CLOSED` and stores nothing. A transfer that has its answer answers as before. One stored before the closure that has no answer yet is not sent again: the request answers the same 403, and its inquiry asks the bank and settles it.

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

`POST /banking/firmbanking/void` makes a request id void, asking the bank to cancel a transfer it was sent, and says whether it could.

`POST /banking/firmbanking/void` takes `requestId` and makes sure that a firm banking request with that id never reaches the bank, decision [0055](decisions/archive/0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md). Without a row it stores one as `CANCELLED`. A `PENDING` row with `asks = 0` and no lease, or a lease that ran out, becomes `CANCELLED` through one `UPDATE` with those conditions, and the lease only takes a `PENDING` row, so a request and a void at once end with exactly one of them. It answers 200 with `requestId` and `outcome`: `VOIDED`, `FAILED` for a transfer the bank refused, `APPLIED` for one the bank accepted, and `BANK_ANSWER_UNKNOWN` for a `PENDING` row with `asks` above 0 or a lease that is held, which stays as it is and can be asked again. A late transfer under a voided id never reaches the bank. It normally answers `transferStatus` `FAILED`. With payout preparation enabled, a void that won before admission leaves a cancelled row without admission. A late request then answers 500. Inquire with the same id to resolve the outcome. remittance-service calls it before a refund by hand, and the gateway does not route it.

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

`POST /banking/info` asks the bank about an account, with the check a [registration](#post-bankingaccountregister) makes. `valid` is `true` for an account the bank confirmed. For an account that is refused it is `false` and `refusalCode` names the reason: `NO_SUCH_ACCOUNT`, `ACCOUNT_SUSPENDED` or `HOLDER_MISMATCH` from the bank, the codes it refuses a transfer to that account with, or `COMPANY_ACCOUNT` for the company account of JayPay. `refusalCode` is `null` for a valid account. It answers 400 `INVALID_BANK_ACCOUNT` when the bank name or the account number is missing or blank, and 503 `BANK_ACCOUNT_NOT_CONFIRMED` when the bank did not answer, which says nothing about the account.

`holderBusinessNumber` is the business registration number the holder of the account should have, ten digits without hyphens, or 400 `INVALID_BUSINESS_NUMBER` before the bank is asked. It is left out or null by a caller that compares no holder. With it, the bank compares the number with that of the holder: `holderConfirmed` is `true` only when the account is valid and the bank said that this business holds it, and another holder is `HOLDER_MISMATCH`. Without it `holderConfirmed` is `false`, also for a valid account. A caller that sent the number and gets a valid account without `holderConfirmed` `true`, such as from a banking-service that does not know the field, takes it as no answer. The name of the holder is not answered. Decision [0298](decisions/0298-the-bank-compares-the-holder-of-a-merchant-account-by-its-business-number.md).

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `holderBusinessNumber` | `string or null` |

Response body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `holderConfirmed` | `boolean` |
| `refusalCode` | `one of NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, HOLDER_MISMATCH, COMPANY_ACCOUNT, or null` |
| `valid` | `boolean` |

### POST `/banking/statement-reconciliation/differences/{differenceId}/investigate`

`POST /banking/statement-reconciliation/differences/{differenceId}/investigate` and `/resolve` move a difference on with `reasonCode`, `reason` and, to resolve, the evidence in `reference`, and the staff member from `X-JayPay-Staff`.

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

`GET /flows` returns the 50 newest flows by start time, each with its status, member id, amount, start and last time, last step, failed step and step count. `?flowType=RECHARGE`, `REMITTANCE`, `PAYMENT` or `SETTLEMENT` keeps one type, and any other type answers 400 `INVALID_FLOW_TYPE`. `?status=IN_PROGRESS`, `SUCCEEDED` or `FAILED` keeps one status, and any other status answers 400 `INVALID_STATUS`. The two filters combine, and the type is checked first. `?q=` keeps the flows whose `flowId` holds the text, case ignored, or whose `membershipId` is the text.

It pages newest first by start time and then by flow: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, an opaque mark of the start time and the flow of the last row, so flows that started at the same time page without a gap. It answers `flows` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `string` | no |
| `flowType` | `string` | no |
| `q` | `string` | no |
| `size` | `int32` | no |
| `status` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `flows[].amount` | `int64` |
| `flows[].failedStep` | `string` |
| `flows[].flowId` | `string` |
| `flows[].flowType` | `string` |
| `flows[].lastStep` | `string` |
| `flows[].membershipId` | `string` |
| `flows[].startedAt` | `string` |
| `flows[].status` | `string` |
| `flows[].stepCount` | `int32` |
| `flows[].updatedAt` | `string` |
| `nextBefore` | `string` |

### GET `/flows/parked-records`

The Kafka records the reader of this service parked because their handler does not take them, and how many there are. A record leaves the list when it is processed again or closed.

It pages as every queue of work does, by `parkedAt` and then by topic, partition and offset, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the record of the last row, so records parked at the same time page without a gap. It answers `records`, `nextAfter`, null on the last page, and `total`, the records of the whole queue. A record ended while staff page leaves the queue without moving the records after the mark. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Response body:

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `records` | `list of object` |
| `records[].error` | `string` |
| `records[].offset` | `int64` |
| `records[].parkedAt` | `string`, a time |
| `records[].partition` | `int32` |
| `records[].topic` | `string` |
| `records[].tries` | `int32`, how often the handler got the record |
| `records[].value` | `string`, the value of the record as text |
| `total` | `int64` |

### POST `/flows/parked-records/{topic}/{partition}/{offset}/close`

A staff member ends a parked record without processing it. The staff member is the header `X-JayPay-Staff`, which the gateway sets. The row stays, with the name, the reason and the evidence.

The request body and the response body are those of `process-again` below, with `endedHow` `CLOSED`.

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN` for a record that was processed again or closed before.

### POST `/flows/parked-records/{topic}/{partition}/{offset}/process-again`

A staff member hands a parked record to its handler again. A step the service already holds keeps its first copy, so a repeat changes nothing. When the handler takes it, the record leaves the list. When it does not, the row keeps the new error and one more try.

Request body:

| Field | Type |
| --- | --- |
| `reason` | `string`, 1 to 1000 characters |
| `reasonCode` | `string`: `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` or `OTHER` |
| `reference` | `string`, up to 200 characters, optional |

Response body:

| Field | Type |
| --- | --- |
| `endedBy` | `string` |
| `endedHow` | `string`: `PROCESSED` |
| `offset` | `int64` |
| `partition` | `int32` |
| `topic` | `string` |

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN`, 409 `RECORD_STILL_REFUSED` when the handler still does not take the record.

### GET `/flows/{flowType}/{flowId}`

`GET /flows/{flowType}/{flowId}` returns one flow with its steps in the order of its flow type, or 404 `FLOW_NOT_FOUND`.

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

`GET /memberships` returns one page of the members, searched by name or member id, without their email or address.

`GET /memberships` lists the members for the admin console, newest first, one page at a time. Each member carries `membershipId`, `name`, `corp` and `valid`, and neither the email nor the address, which only `GET /memberships/{membershipId}` shows. `search` of digits only finds the member with that id, and any other `search` finds the members whose name holds it, without regard to case and with `%` and `_` taken as they are. The email is stored encrypted, so it cannot be searched. `page` counts from 0, and `size` is 20 unless given and at most 100. The answer adds `page`, `size` and `total`, the number of members that match. A request of the customer site answers 403 `NOT_YOUR_MEMBERSHIP`, whatever member it names, and the customer site has no route to it.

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

`GET /memberships/address/{addressName}` returns the members at one address.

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

### GET `/memberships/members-of-before/bank-account-checks`

`GET /memberships/members-of-before/bank-account-checks` counts what [the check of the members of before](runbooks/members-of-before.md) would turn off, and writes nothing. Only a staff member of `X-JayPay-Staff` may send it, and anyone else gets 403 `STAFF_NOT_NAMED`. The gateway routes it and the `POST` for an admin only. It reads the valid members after the id `after` in the order of their id, `size` of them, 50 unless sent and 200 at most, and 400 `INVALID_QUEUE_PAGE` refuses another `after` or `size`. For each it asks banking-service for the current account, [`GET /banking/account/{membershipId}`](#get-bankingaccountmembershipid), and the bank about that account, [`POST /banking/info`](#post-bankinginfo). `confirmed` counts the members whose account the bank confirms, `withoutABankAccount` the ones with no current account, which is 404 `BANK_ACCOUNT_NOT_FOUND` or an account whose `linkedStatusIsValid` is false, `refusedByTheBank` the ones whose account the bank refuses, and `notAnswered` the ones banking-service or the bank did not answer about, with an answer of another status, with a 200 that does not say `linkedStatusIsValid` or says true without an account number, or with a refusal code this release does not know. `members` names every member that is not confirmed with its `finding`, and `valid` true. `turnedOff` and `validAgain` are 0. `nextAfter` is the id to send as `after` for the next page, and null after the last one. Decision [0287](decisions/0287-staff-check-the-members-of-before-against-the-bank-page-by-page.md).

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `checked` | `integer` |
| `confirmed` | `integer` |
| `withoutABankAccount` | `integer` |
| `refusedByTheBank` | `integer` |
| `notAnswered` | `integer` |
| `turnedOff` | `integer` |
| `validAgain` | `integer` |
| `members` | `array of object` |
| `members[].membershipId` | `string` |
| `members[].finding` | `one of NO_BANK_ACCOUNT, NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, HOLDER_MISMATCH, COMPANY_ACCOUNT, NOT_ANSWERED` |
| `members[].valid` | `boolean` |
| `nextAfter` | `string or null` |

### GET `/memberships/merchants`

`GET /memberships/merchants` returns the id, the name and the corporate flag of the valid corporate members, a page at a time.

`GET /memberships/merchants` lists the valid corporate members, the ones payment-service accepts as a merchant, so a corporate member that has not registered a bank account yet is not in it, with the same three fields, newest first and a page at a time with `size`, 50 when it is not sent, and `before`. `name` keeps the merchants whose name holds it, ignoring case and the spaces around it. `ids`, 1 to 200 membership ids separated by commas and sent alone, answers those of them that are merchants, and any other `ids` answers 400 `INVALID_MERCHANT_IDS`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `ids` | `string` | no |
| `name` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `merchants` | `list of object` |
| `merchants[].corp` | `boolean` |
| `merchants[].membershipId` | `string` |
| `merchants[].name` | `string` |
| `nextBefore` | `int64` |

### GET `/memberships/pending-accounts`

`GET /memberships/pending-accounts` lists the `PENDING` members oldest first by `pendingSince` and then by `membershipId`, with `membershipId`, `name`, `pendingSince`, `checks` and `givenUp`, to staff only, and answers 403 `STAFF_NOT_NAMED` to any other caller. The admin console shows it on the Reviews page.

It pages as every queue of work does, the oldest row first so the row that waited longest is on the first page: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last row. It answers `nextAfter`, null on the last page, and `total`, the rows of the whole queue. A row handled while staff page leaves the queue without moving the rows after the mark. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `pendingAccounts` | `list of object` |
| `pendingAccounts[].checks` | `int32` |
| `pendingAccounts[].givenUp` | `boolean` |
| `pendingAccounts[].membershipId` | `string` |
| `pendingAccounts[].name` | `string` |
| `pendingAccounts[].pendingSince` | `instant` |
| `total` | `int64` |

### GET `/memberships/{membershipId}`

`GET /memberships/{membershipId}` returns one member, or answers 404 `MEMBERSHIP_NOT_FOUND` when the id names no member.

`GET /memberships/{membershipId}` answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site, which the gateway marks with `X-JayPay-Customer-Site`, names another member in `X-JayPay-Member-Id` or no member. A request without the mark, which is how the other services and the admin console call, is answered as before.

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

`GET /memberships/{membershipId}/changes` lists the history of a member newest first, 50 rows unless `size` asks for 1 to 200, older than `before` when given, and answers `nextBefore` for the next page. Each row carries `changeId`, `field`, `valueBefore`, `valueAfter`, `changedBy`, `staff`, `reasonCode`, `reason`, `reference` and `changedAt`, and `staff` is null unless the admin console asks. The customer site reads only its own member, 404 `MEMBERSHIP_NOT_FOUND` answers a member that does not exist, and 400 `INVALID_PAGE` a bad `size` or `before`.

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
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, INSIDE_THE_NETWORK, SIGN_UP_UNDONE, SIGN_UP_AGAIN, BANK_ACCOUNT_CONFIRMED` |
| `changes[].reference` | `string` |
| `changes[].service` | `string` |
| `changes[].staff` | `string` |
| `changes[].valueAfter` | `string` |
| `changes[].valueBefore` | `string` |
| `nextBefore` | `int64` |

### GET `/memberships/{membershipId}/name`

`GET /memberships/{membershipId}/name` returns the name and the corporate flag of a valid member.

`GET /memberships/{membershipId}/name` answers any caller with `membershipId`, `name` and `corp` of a valid member, so the customer site can show whom money goes to. A member that does not exist or is not valid, which a member is until it has registered a bank account, answers 404 `MEMBERSHIP_NOT_FOUND`. It carries neither the email nor the address and decrypts nothing. Decision [0046](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0046-another-member-is-shown-only-the-name.md).

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `corp` | `boolean` |
| `membershipId` | `string` |
| `name` | `string` |

### POST `/memberships`

A sign-up through the customer site with `corp: true` answers 403 `CORPORATE_BY_STAFF` and stores nothing, because the staff makes a member corporate with the edit below, see decision [0028](decisions/archive/0.12.0/0028-the-staff-makes-a-member-corporate.md).

`POST /memberships` signs a member up. It answers 400 `NAME_REQUIRED`, `EMAIL_REQUIRED`, `PASSWORD_REQUIRED` or `ADDRESS_REQUIRED` when that field is missing or blank, 400 `NAME_TOO_LONG` or `ADDRESS_TOO_LONG` for more than 255 characters, 400 `EMAIL_MALFORMED` for an email that is not of the form `name@domain.tld`, 400 `PASSWORD_REFUSED` with the rule the password breaks, 409 `EMAIL_TAKEN` for an email that has an account, 503 `ACCOUNTS_NOT_AVAILABLE` when Keycloak cannot be reached and nobody was signed up, 503 `ACCOUNT_NOT_CONFIRMED` when it is not known whether Keycloak created the account, and 500 `ACCOUNTS_REFUSE_THE_SERVICE` when Keycloak refuses membership-service itself.

The answer of a new member has `valid` false. The member is valid once it has registered a bank account with [`POST /banking/account/register`](#post-bankingaccountregister), and until then its top-ups, remittances and payments are refused at the request, see [Sign-up of a member](flow-states.md#sign-up-of-a-member) and decision [0281](decisions/0281-a-sign-up-stores-a-member-that-is-not-valid-until-it-registers-a-bank-account.md). A sign-up that goes on with a member whose account was pending answers the `valid` that is stored for it.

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

### POST `/memberships/members-of-before/bank-account-checks`

`POST /memberships/members-of-before/bank-account-checks` checks a page as [the `GET`](#get-membershipsmembers-of-beforebank-account-checks) does, with `after` and `size` in the query, and turns off every member it finds without a current account or with an account the bank refuses. It needs the staff member of `X-JayPay-Staff`, `reasonCode`, `reason` and an optional `reference`: 403 `STAFF_NOT_NAMED`, 400 `REVIEW_REASON_REQUIRED` and 400 `REVIEW_REASON_CODE_UNKNOWN` refuse it before anything is asked. One transaction sets `is_valid` false for a member that is valid and writes its `VALID` row of `membership_change` by `STAFF`, whose reason is the finding, a colon and the reason of the request. A member that is not valid any more, because another request turned it off, gets no row. A member that was not answered about stays valid. After it turned a member off, the request asks about that member once more, and when the bank confirms its account now, because the member registered one meanwhile, it turns the member on again with a second row whose reason begins with `BANK_ACCOUNT_CONFIRMED_ON_THE_SECOND_CHECK`. `turnedOff` counts the members the request turned off, `validAgain` the ones of them it turned on again, and `valid` of a member is the flag after the request. The same request again, or from the start, changes nothing more. It touches no wallet, see [the runbook](runbooks/members-of-before.md) for when to run it.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `int64` | no |
| `size` | `int32` | no |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `checked` | `integer` |
| `confirmed` | `integer` |
| `withoutABankAccount` | `integer` |
| `refusedByTheBank` | `integer` |
| `notAnswered` | `integer` |
| `turnedOff` | `integer` |
| `validAgain` | `integer` |
| `members` | `array of object` |
| `members[].membershipId` | `string` |
| `members[].finding` | `one of NO_BANK_ACCOUNT, NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, HOLDER_MISMATCH, COMPANY_ACCOUNT, NOT_ANSWERED` |
| `members[].valid` | `boolean` |
| `nextAfter` | `string or null` |

### POST `/memberships/pending-accounts/{membershipId}/check-again`

`POST /memberships/pending-accounts/{membershipId}/check-again` asks Keycloak again for a `PENDING` member with `reasonCode`, `reason` and an optional `reference` and the staff member of `X-JayPay-Staff`, whatever its checks, and answers `outcome` `ACCOUNT_CREATED` or `SIGN_UP_UNDONE`. The undone sign-up writes `STAFF` rows in `membership_change`. Keycloak without an answer gives 503 `ACCOUNTS_NOT_AVAILABLE`, and a member that is not `PENDING` 404 `PENDING_ACCOUNT_NOT_FOUND`. Every check writes a row of `member_account_action` with the action `CHECK_AGAIN`, its outcome, `STAFF`, the staff member and the reason.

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

`PUT /memberships/{membershipId}` edits the member of the path. It answers 404 `MEMBERSHIP_NOT_FOUND` when the id names no member, before it asks Keycloak anything, and 400 `MEMBERSHIP_ID_MISMATCH` when the body sends a `membershipId` that is not the one of the path. The body may leave `membershipId` out. It answers 400 `NAME_REQUIRED`, `EMAIL_REQUIRED` or `ADDRESS_REQUIRED` when that field is missing or blank, 400 `NAME_TOO_LONG` or `ADDRESS_TOO_LONG` for more than 255 characters, 400 `EMAIL_MALFORMED`, 409 `EMAIL_TAKEN` for an email that another account has, and the 503 and 500 answers of the sign-up when Keycloak does not take the change. None of these changes the member, and the same edit sent again settles a 503. Without the member's own mark it answers 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN` and 403 `STAFF_NOT_NAMED`, and the member's own request that makes it corporate answers 403 `CORPORATE_BY_STAFF`. `PUT /memberships/merchants` does the same for the member that `membershipId` of the body names, and answers 400 `MEMBERSHIP_ID_REQUIRED` when it is missing or no number. The request has no `valid`, and one that an older console sends is ignored whatever it holds: an edit keeps the stored `valid` of the member, answers it and records no change of it. Only [`PUT /memberships/{membershipId}/confirmed-bank-account`](#put-membershipsmembershipidconfirmed-bank-account) makes a member valid.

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

Response body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
| `valid` | `boolean` |

### PUT `/memberships/{membershipId}/confirmed-bank-account`

`PUT /memberships/{membershipId}/confirmed-bank-account` tells membership-service that the bank confirmed an account the member registered. It takes no body. Only banking-service may send it, named in `X-JayPay-Service` or by its service token, see [Service identity](../SECURITY.md#service-identity): a request without the name of a service answers 403 `SERVICE_NOT_NAMED`, and another service, a staff member or the customer site answers 403 `CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER`. Both gateways remove `X-JayPay-Service`, so no request from outside passes. A member that is not valid becomes valid, and the same transaction writes one `VALID` row of `membership_change` by `SYSTEM` with the reason code `BANK_ACCOUNT_CONFIRMED` and the calling service. A member that is valid already gets the same answer and no row, so the notice may be sent any number of times, and of two notices at once one writes the row. An id that names no member, or is no number, answers 404 `MEMBERSHIP_NOT_FOUND`. The route does not ask banking-service whether the account exists.

Response body: `object`

| Field | Type |
| --- | --- |
| `membershipId` | `string` |
| `valid` | `boolean` |

## money-aggregation-service

### POST `/money/aggregation/get-money-sum-by-address`

`POST /money/aggregation/get-money-sum-by-address` returns the sum of the balances at one address.

The service reads the member ids at the address from `GET /memberships/address/{addressName}`, with the address as one encoded path segment. It asks `POST /money/member-money` for their wallets in batches of at most 100 ids and returns the sum of the balances. It asks for no balance when nobody lives at the address and returns 0. The admin console shows this sum next to the one from money-query-service.

When either service does not answer, answers a status other than 2xx, an empty body or a body that is not the JSON it expects, the request answers 503 with the error `MONEY_SUM_NOT_CONFIRMED`, and the same request sent again reads the whole sum again. A call gives up after 2 seconds to connect and 10 seconds in all. A request without `address` answers 500.

Request body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |

Response body: `int64`

## money-query-service

### GET `/money/query/get-money-sum-by-address/{address}`

`GET /money/query/get-money-sum-by-address/{address}` returns the total that the top-ups of wallet-service added for one address.

Request body: none

Response body: `int64`

The total leaves out the top-ups that wait for the address of their member. `GET /money/query/recharges-waiting-for-address` says how many wait.

### GET `/money/query/jobs`

`GET /money/query/jobs` lists the scheduled jobs of money-query-service, which is one: `forget-handled-recharges`, the deletion of the records of `outlast_inbox` that are older than 30 days, decision [0268](decisions/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md). Its `periodSeconds` is 3600 and its `offsetSeconds` 300: one run in each hour from five minutes past. The answer has the fields of [`GET /wallet/jobs`](#get-walletjobs), and the Scheduled jobs page of the admin console reads it every 15 seconds. `openRun` is the row of `scheduled_job_run` without an end, and `openRun.movedAt` the time of its last batch.

Request body: none

### GET `/money/query/jobs/{name}`

`GET /money/query/jobs/{name}` answers one scheduled job with what it does at `readAt`, with the fields, the states and the errors of [`GET /wallet/jobs/{name}`](#get-walletjobsname). Where a CronJob starts the job, no instance looks between two wakes, so `RUN_ASKED` and `WAITING` can stand for up to an hour.

Request body: none

### GET `/money/query/jobs/{name}/changes`

`GET /money/query/jobs/{name}/changes` lists what staff did to the job, newest first, as [`GET /wallet/jobs/{name}/changes`](#get-walletjobsnamechanges) does, with the same pages and errors.

Request body: none

### POST `/money/query/jobs/{name}/pause`

`POST /money/query/jobs/{name}/pause` keeps the job from starting a run until `until`, and only an admin may send it through the gateway. A run that is open ends `STOPPED` after the batch it is in. While the job is paused the old records stay and no total changes. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/pause`](#post-walletjobsnamepause).

### POST `/money/query/jobs/{name}/resume`

`POST /money/query/jobs/{name}/resume` ends the pause of the job before its time and starts nothing. A run the pause stopped is not taken up again, and the run of the next slot deletes what it left. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/resume`](#post-walletjobsnameresume).

### POST `/money/query/jobs/{name}/run-now`

`POST /money/query/jobs/{name}/run-now` asks for one run of the job outside its schedule. The next look starts it: a minute later at most where the service starts the job, and at the next wake of the CronJob, up to an hour later, in a cluster. The run has no slot, so the timer still starts the run of its hour. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/run-now`](#post-walletjobsnamerun-now).

### GET `/money/query/parked-records`

The Kafka records the reader of this service parked because their handler does not take them, and how many there are. A record leaves the list when it is processed again or closed.

It pages as every queue of work does, by `parkedAt` and then by topic, partition and offset, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the record of the last row, so records parked at the same time page without a gap. It answers `records`, `nextAfter`, null on the last page, and `total`, the records of the whole queue. A record ended while staff page leaves the queue without moving the records after the mark. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Response body:

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `records` | `list of object` |
| `records[].error` | `string` |
| `records[].offset` | `int64` |
| `records[].parkedAt` | `string`, a time |
| `records[].partition` | `int32` |
| `records[].topic` | `string` |
| `records[].tries` | `int32`, how often the handler got the record |
| `records[].value` | `string`, the value of the record as text |
| `total` | `int64` |

### POST `/money/query/parked-records/{topic}/{partition}/{offset}/close`

A staff member ends a parked record without processing it. The staff member is the header `X-JayPay-Staff`, which the gateway sets. The row stays, with the name, the reason and the evidence.

The request body and the response body are those of `process-again` below, with `endedHow` `CLOSED`.

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN` for a record that was processed again or closed before.

### POST `/money/query/parked-records/{topic}/{partition}/{offset}/process-again`

A staff member hands a parked record to its handler again. A top-up that was counted before is not counted again, because its message id is in the inbox. When the handler takes it, the record leaves the list. When it does not, the row keeps the new error and one more try.

Request body:

| Field | Type |
| --- | --- |
| `reason` | `string`, 1 to 1000 characters |
| `reasonCode` | `string`: `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` or `OTHER` |
| `reference` | `string`, up to 200 characters, optional |

Response body:

| Field | Type |
| --- | --- |
| `endedBy` | `string` |
| `endedHow` | `string`: `PROCESSED` |
| `offset` | `int64` |
| `partition` | `int32` |
| `topic` | `string` |

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN`, 409 `RECORD_STILL_REFUSED` when the handler still does not take the record.

### GET `/money/query/recharges-waiting-for-address`

Returns the top-ups that are not in a region total yet because the address of their member could not be read, the one that waits longest first.

It pages as every queue of work does, by `waitingSince` and then by `messageId`, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the `messageId` of the last row, so top-ups that started to wait at the same time page without a gap. It answers `recharges`, `nextAfter`, null on the last page, and `total`, every top-up that waits. A top-up added or closed while staff page leaves the queue without moving the top-ups after the mark. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body:

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `total` | `int64`, every top-up that waits |
| `recharges[].messageId` | `string` |
| `recharges[].rechargingRequestId` | `string` |
| `recharges[].membershipId` | `string` |
| `recharges[].amount` | `int64` |
| `recharges[].rechargedAt` | `string`, a time |
| `recharges[].reason` | `string`, of the last try: `MEMBERSHIP_NOT_ANSWERING`, `MEMBER_NOT_FOUND` or `MEMBER_WITHOUT_ADDRESS` |
| `recharges[].waitingSince` | `string`, a time |
| `recharges[].tries` | `int32`, the tries after the top-up was kept |
| `recharges[].triedAt` | `string`, a time, or `null` before the first try |

### POST `/money/query/recharges-waiting-for-address/{messageId}/close`

A staff member ends the wait of one top-up, which is then never added to a region total. The staff member is the header `X-JayPay-Staff`, which the gateway sets.

Request body:

| Field | Type |
| --- | --- |
| `reason` | `string`, 1 to 1000 characters |
| `reasonCode` | `string`: `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` or `OTHER` |
| `reference` | `string`, up to 200 characters, optional |

Response body:

| Field | Type |
| --- | --- |
| `messageId` | `string` |
| `closedBy` | `string` |

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECHARGE_NOT_KEPT`, 409 `RECHARGE_NOT_WAITING` for a top-up that was added or closed before.

## money-service

**Every change of a balance**

Every change of a balance takes a JSON body with `requestId`, `targetMembershipId` and `amount`, except a refund, which takes `requestId` and `refundedRequestId`.

- `amount` is a whole number from 1 to 10000000. Any other amount answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.
- `requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id records a `wallet_change` row under it. A repeated request answers with the result of the first and changes nothing. A request that reuses an id for another member, direction or amount answers 409 with `{"error":"REQUEST_ID_REUSED"}`, and so does one that reuses it for another merchant or fee, for the other kind of debit, with or without `bankTransfer`, or for the refund of another debit, when the first was recorded in `ledger_command`. A missing or malformed id answers 400 with `{"error":"INVALID_REQUEST_ID"}`.
- `wallet` holds one row per member, a unique `membership_id`, and a `bigint` balance that a check constraint keeps at or above 0. An increase is one `INSERT ... ON CONFLICT DO UPDATE` that adds the amount, so concurrent top-ups all count and a first top-up creates the only row. A decrease is one `UPDATE ... WHERE balance >= amount`, so it fails instead of going below 0.
- The answer carries `moneyChangingRequestId`, the request id, `moneyChangingType` `1` for an increase or `2` for a decrease, `moneyChangingResultStatus` `1` for success, `2` for failure or `4` for an increase or a decrease that was made void, and `amount`.

### GET `/ledger/bank-balance/checkpoint`

`GET /ledger/bank-balance/checkpoint` answers the state of the checkpoint of the comparison of the bank balance: the facts it keeps, the eligibility that follows from them, what keeps it from being trusted, its head, whose `summed` is null when its sums cannot be read, the open repair with its reads and its candidate, whose failures name only their kind while the log of the worker keeps what the database said, `worksOpen`, the open works of coverage, revision and recount that `GET /ledger/bank-balance/checkpoint/works` lists, and a page of the lines found added to an entry after it was posted, newest first. It answers only a staff member that a console names in `X-JayPay-Staff`, and refuses any other call, one that names a service or comes from the customer site included, with 403 `STAFF_NOT_NAMED`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `blockers[]` | `one of HISTORY_STOPPED, FINDINGS_UNSETTLED, LINES_UNSEEN, READS_DIFFER, QUARANTINED, CANDIDATE_WAITS_FOR_APPROVAL, VERIFICATION_OWED, HEAD_NOT_VERIFIED, VERIFICATION_FAILED` |
| `eligibility` | `one of VERIFIED, UNVERIFIED, VERIFICATION_FAILED, SUM_MISMATCH, REBUILD_PENDING, INTEGRITY_FINDING, WATERMARK_REGRESSED, GENERATION_UNKNOWN` |
| `facts.candidateConfirmed` | `boolean` |
| `facts.findingsUnsettled` | `int64` |
| `facts.headStanding` | `one of VERIFIED, UNVERIFIED, VERIFICATION_FAILED` |
| `facts.historyStopped` | `one of WATERMARK_REGRESSED, GENERATION_UNKNOWN` |
| `facts.linesUnseen` | `int64` |
| `facts.quarantinedFromCheckpointId` | `int64` |
| `facts.readsDiffer` | `boolean` |
| `facts.verificationOwedForCheckpointId` | `int64` |
| `findings[].accountType` | `string` |
| `findings[].amount` | `int64` |
| `findings[].entryKey` | `string` |
| `findings[].events[].event` | `string` |
| `findings[].events[].recordedAt` | `instant` |
| `findings[].findingId` | `int64` |
| `findings[].foundAt` | `instant` |
| `findings[].foundBy` | `string` |
| `findings[].lineId` | `int64` |
| `findings[].settled` | `boolean` |
| `head.checkpointId` | `int64` |
| `head.cutOff` | `instant` |
| `head.origin` | `string` |
| `head.summed` | `sums` |
| `head.watermark` | `string` |
| `nextBefore` | `int64` |
| `repair.candidate.candidateId` | `int64` |
| `repair.candidate.confirmedAt` | `instant` |
| `repair.candidate.pendingRevision` | `int64` |
| `repair.candidate.summed` | `sums` |
| `repair.changedAt` | `instant` |
| `repair.cursorCheckpointId` | `int64` |
| `repair.earliestInvalidCheckpointId` | `int64` |
| `repair.lastFailure` | `one of TIMED_OUT, LOCK_NOT_AVAILABLE, SERIALIZATION_FAILED, UNREADABLE, DATABASE_FAILED` |
| `repair.quarantinedFromCheckpointId` | `int64` |
| `repair.reads[].complete` | `boolean` |
| `repair.reads[].failure` | `one of TIMED_OUT, LOCK_NOT_AVAILABLE, SERIALIZATION_FAILED, UNREADABLE, DATABASE_FAILED` |
| `repair.reads[].findingsUnsettled` | `int64` |
| `repair.reads[].linesNotOfTheirEntry` | `int64` |
| `repair.reads[].linesUnseen` | `int64` |
| `repair.reads[].ordinal` | `int32` |
| `repair.reads[].readAt` | `instant` |
| `repair.reads[].scanFinished` | `boolean` |
| `repair.reads[].summed` | `sums` |
| `repair.readsKept` | `int64` |
| `repair.repairId` | `int64` |
| `repair.scope` | `one of FROM_STEP, ROOT` |
| `repair.scopeReason` | `one of LINEAGE_BROKEN, SUMS_OVERFLOW, STEP_UNREADABLE, NOTHING_FOUND, READS_DISPOSED` |
| `repair.startedAt` | `instant` |
| `repair.state` | `one of LOCATING, READING, CONFIRMED, READS_DIFFER` |
| `revision` | `int64` |
| `trusted` | `boolean` |
| `worksOpen` | `int64` |

The answer is read in one snapshot, and is a 500 when the unsettled findings cannot be counted in it, as while another transaction locks them. `eligibility` is the first fact that applies, in the order history stopped, an open incident, a quarantine and the standing of the head, and `blockers` names every fact that keeps the checkpoint from being trusted, in that order, and is empty when `trusted` is true. A `sums` object has `openings`, `remittances`, `payouts`, `other`, `rechargesHeld`, `entries` and `lines`, each an `int64`. `repair` is null without an open repair, `candidate` is null until two complete reads agree, and its `candidateId` names it in the approval, and `head` is null before the first checkpoint. `repair.reads` holds the latest 20 reads and every complete one, and `readsKept` counts all the reads of the repair. `before` and `size` page `findings` only, by `findingId`, and `settled` is true once an event closed the finding. A person approves a candidate, records an event on findings, disposes of reads that differ, restarts a stopped history and ends an obligation with the five steps of decision [0187](decisions/archive/0.21.0/0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md).

### GET `/ledger/bank-balance/checkpoint/works`

`GET /ledger/bank-balance/checkpoint/works` answers `{"works":[…],"nextAfter":…,"total":…}`: the open works of coverage, revision and recount that the checkpoint of the bank balance owes, each with its kind in `work`, its `id` within that kind, its `reason`, its generation, its days and `since`, the time it was opened. It pages as every queue of work does, by `since`, then by `work` and then by `id`, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time, the kind and the id of the last row, so works opened at the same time page without a gap. It answers `nextAfter`, null on the last page, and `total`, every open work. A work ended while staff page leaves the list without moving the works after the mark. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`. It answers only a staff member that a console names in `X-JayPay-Staff`, as `GET /ledger/bank-balance/checkpoint` does, and the admin console routes it for every staff role.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `total` | `int64` |
| `works[].firstDay` | `date` |
| `works[].generationId` | `int64` |
| `works[].id` | `int64` |
| `works[].lastDay` | `date` |
| `works[].nextDay` | `date` |
| `works[].reason` | `string` |
| `works[].since` | `instant` |
| `works[].work` | `one of COVERAGE, REVISION, RECOUNT` |

### GET `/ledger/bank-balance/comparisons`

`GET /ledger/bank-balance/comparisons` lists the days compared with the balance of the bank, newest first, with the figures that explain the gap.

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
| `comparisons[].builtOnComparisonId` | `int64` |
| `comparisons[].builtOnSumsState` | `one of VERIFIED, UNVERIFIED, VERIFICATION_FAILED, SUM_MISMATCH` |
| `comparisons[].builtOnVerificationId` | `int64` |
| `comparisons[].comparedAt` | `instant` |
| `comparisons[].comparisonId` | `int64` |
| `comparisons[].completionMode` | `one of BEFORE_THE_FENCE, LEGACY_WITH_SHADOW, CHECKPOINT, FULL_REFERENCE` |
| `comparisons[].cutOff` | `instant` |
| `comparisons[].day` | `date` |
| `comparisons[].evidence` | `one of BOTH_MATCH, OLD_DIFFERS, NEW_DIFFERS, NOT_COMPARABLE` |
| `comparisons[].firstTriedAt` | `instant` |
| `comparisons[].lastTriedAt` | `instant` |
| `comparisons[].ledgerBalance` | `int64` |
| `comparisons[].openingBalances` | `int64` |
| `comparisons[].outcome` | `one of STATEMENT_NOT_RECONCILED, BANKING_DID_NOT_ANSWER, LEDGER_NOT_READ, AGREES, EXPLAINED, DIFFERENCE_FOUND` |
| `comparisons[].payoutsInFlight` | `int64` |
| `comparisons[].remittancesInFlight` | `int64` |
| `comparisons[].revisable` | `boolean` |
| `comparisons[].statementDifferences` | `int64` |
| `comparisons[].statementRevision` | `int32` |
| `comparisons[].topUpsInFlight` | `int64` |
| `comparisons[].unexplained` | `int64` |
| `nextBefore` | `int64` |

`completionMode` is how a completed day was compared, `BEFORE_THE_FENCE` for a day completed before money migration `0060`, and null for a day not compared yet. `evidence` is the evidence of the observation the day was completed with, its original, and null for a day without one. `revisable` is true when that original has a watermark and a generation it trusts, see decision [0184](decisions/archive/0.21.0/0184-a-completed-day-of-the-bank-balance-is-bound-to-its-observation-and-a-fence-stops-the-releases-before.md).

### GET `/ledger/bank-balance/differences`

`GET /ledger/bank-balance/differences` lists the unresolved balance differences, and every one with `state=all`, and `GET /ledger/bank-balance/differences/{differenceId}/changes` every change of one.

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

### GET `/ledger/cash-reconciliation/days`

`GET /ledger/cash-reconciliation/days` answers what the matching of the lines of the bank with the ledger says of each day, see [flow-states.md](flow-states.md#days-of-the-bank-judged-against-the-ledger). It only reads what the pass kept: it asks banking-service nothing and computes no result. Send `from` and `to`, both included and at most 100 days apart, or `day` alone, with `history=true` for every result of that day. The days come oldest first. Any other query is refused with 400 `INVALID_DAYS`, and a database that cannot be read with 503 `CASH_RECONCILIATION_NOT_READ`, never with an empty list. Read `pass` with every `result`: a pass that stopped without naming a day, as when banking-service did not answer, judges no day while it is stopped, the earlier results stay shown, and `pass` names the reason and since when.

A day has either a `result`, `BALANCED` or `DIFFERENCE`, or `waitsFor` with the reason nothing is said of it, and never both. The reasons are `BEFORE_THE_START`, `START_NOT_THE_LEDGER`, `LEDGER_WENT_BACK`, `STATEMENT_NOT_PINNED`, `LINES_NOT_TAKEN`, `LEDGER_NOT_ACCEPTED`, `NOT_JUDGED_YET`, and the reason of `cash_pass` for a day at or after the day that stops the pass or while there is no start. `waitsFor.day` is the day that keeps this one waiting, when one does. A day that waits shows no result, also when an earlier look gave it one: `results` counts the results kept and `history=true` lists them.

`judged` is the newest result and `first` the first one, as they were given. `corrected` is true when the newest result was computed from another revision of the statement of the bank than the first one. A later result from the same statement, as after a match or another accepted ledger, raises `results` and leaves `corrected` false. `gap` is `(ledgerBalance - ledgerAtStart) - ledgerOnly + bankOnly - (bankClose - bankAtStart)`, and a day is `BALANCED` only with a `gap` of 0 and no `exceptions`. `timingItems` counts the matches and pairs with one side inside the day and the other after it, which are no exceptions. `reviews` and `payouts` are among the `exceptions`. `agreement` holds the result against the daily comparison of the balances: `SAME`, `STRICTER` when only the matching found something, `MISSED` when only the comparison did, and `NOT_COMPARABLE` when the two did not read the same statement and the same ledger. `statement.listedAtWhenPinned` is when banking-service listed the statement that was pinned, not when it was last checked, and `statement.stillRead` is false for a day before `pass.statementsReadFrom`, whose correction the pass no longer sees. Amounts, transaction ids and `basisId` are strings, and what is not known is null.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `day` | `date` | no |
| `from` | `date` | no |
| `history` | `one of true, false` | no |
| `to` | `date` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `days[].corrected` | `boolean` |
| `days[].day` | `date` |
| `days[].first.exceptions` | `int32` |
| `days[].first.gap` | `string` |
| `days[].first.judgedAt` | `instant` |
| `days[].first.result` | `one of BALANCED, DIFFERENCE` |
| `days[].history[]` | `object`, the fields of `days[].judged` |
| `days[].judged.aggregate.outcome` | `string` |
| `days[].judged.aggregate.statementRevision` | `int32` |
| `days[].judged.aggregate.unexplained` | `string` |
| `days[].judged.agreement` | `one of SAME, STRICTER, MISSED, NOT_COMPARABLE` |
| `days[].judged.bankAtStart` | `string` |
| `days[].judged.bankClose` | `string` |
| `days[].judged.bankOnly` | `string` |
| `days[].judged.exceptions` | `int32` |
| `days[].judged.gap` | `string` |
| `days[].judged.judgedAt` | `instant` |
| `days[].judged.ledger.basisId` | `string` |
| `days[].judged.ledger.cutOff` | `instant` |
| `days[].judged.ledger.incarnation` | `string` |
| `days[].judged.ledger.walkedThrough` | `string` |
| `days[].judged.ledger.watermark` | `string` |
| `days[].judged.ledgerAtStart` | `string` |
| `days[].judged.ledgerBalance` | `string` |
| `days[].judged.ledgerOnly` | `string` |
| `days[].judged.number` | `int32` |
| `days[].judged.payouts` | `int32` |
| `days[].judged.result` | `one of BALANCED, DIFFERENCE` |
| `days[].judged.reviews` | `int32` |
| `days[].judged.statement.digest` | `string` |
| `days[].judged.statement.document` | `string` |
| `days[].judged.statement.keptRevision` | `int32` |
| `days[].judged.statement.revision` | `int32` |
| `days[].judged.timingItems` | `int32` |
| `days[].result` | `one of BALANCED, DIFFERENCE` |
| `days[].results` | `int64` |
| `days[].statement.closingBalance` | `string` |
| `days[].statement.digest` | `string` |
| `days[].statement.document` | `string` |
| `days[].statement.keptRevision` | `int32` |
| `days[].statement.linesTaken` | `boolean` |
| `days[].statement.listedAtWhenPinned` | `instant` |
| `days[].statement.pinnedAt` | `instant` |
| `days[].statement.pins` | `int64` |
| `days[].statement.revision` | `int32` |
| `days[].statement.stillRead` | `boolean` |
| `days[].waitsFor.day` | `date` |
| `days[].waitsFor.reason` | `string` |
| `pass.incompleteDay` | `date` |
| `pass.incompleteReason` | `string` |
| `pass.incompleteSince` | `instant` |
| `pass.lookedAt` | `instant` |
| `pass.statementsReadFrom` | `date` |
| `start.account` | `string` |
| `start.bankAtStart` | `string` |
| `start.bankCloseListedNow` | `string` |
| `start.currency` | `string` |
| `start.day` | `date` |
| `start.isTheLedger` | `boolean` |
| `start.ledgerAtStart` | `string` |

### GET `/ledger/cash-reconciliation/items`

`GET /ledger/cash-reconciliation/items` lists the open items of the matching, the lines of the bank and the entries of the ledger that nothing closed, oldest first, at most `size`, 50 unless it asks for 1 to 200, with `nextAfter` for the next page. With `day` it lists the items that count for that day: a line of a statement up to that day, an entry inside the cut-off and the watermark of `ledgerOfTheDay`, the ledger the comparison accepted for the day, and a line under review that was matched or is listed up to that day. Without an accepted ledger `ledgerOfTheDay` is null and an entry counts by its day. `open=true` is the only value of `open`. `payout` marks an entry of a confirmed payout, which stays open and keeps its day from `BALANCED`. `review` is there for a line the bank changed or withdrew after it was matched, with what was matched and `addsToBankOnly`, what the review adds to `bankOnly` of the day asked for. `started` is false, and the list empty, while the matching has no start. A query it does not know is refused with 400 `INVALID_ITEMS_ASKED`, and a database that cannot be read with 503 `CASH_RECONCILIATION_NOT_READ`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `int64` | no |
| `day` | `date` | no |
| `open` | `one of true` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `day` | `date` |
| `items[].amount` | `string` |
| `items[].currency` | `string` |
| `items[].detail` | `string` |
| `items[].entryKey` | `string` |
| `items[].firstDay` | `date` |
| `items[].itemId` | `string` |
| `items[].ledgerXid` | `string` |
| `items[].occurredAt` | `instant` |
| `items[].payout` | `boolean` |
| `items[].requestId` | `string` |
| `items[].review.addsToBankOnly` | `string` |
| `items[].review.matchedAmount` | `string` |
| `items[].review.matchedBy` | `one of ALLOCATION, PAIR` |
| `items[].review.matchedDay` | `date` |
| `items[].side` | `one of BANK, LEDGER` |
| `items[].state` | `string` |
| `items[].statementDay` | `date` |
| `items[].statementRevision` | `int32` |
| `items[].transactionNumber` | `string` |
| `ledgerOfTheDay.basisId` | `string` |
| `ledgerOfTheDay.cutOff` | `instant` |
| `ledgerOfTheDay.watermark` | `string` |
| `nextAfter` | `int64` |
| `openReviews` | `int64` |
| `started` | `boolean` |

### GET `/ledger/clearing/direct-top-ups`

`GET /ledger/clearing/direct-top-ups` lists the direct top-ups that are open in `DIRECT_TOP_UP_CLEARING`, oldest first: each owner of that account whose lines do not add up to 0, with `requestId`, the request id of the top-up, `membershipId`, `null` when no wallet change has that request id, `amount`, `openedAt` and `ageSeconds`. `olderThanSeconds` keeps only the items open for at least that long, and 0, the default, keeps every item, and anything but one whole number from 0 answers 400 `INVALID_AGE`. It pages as every queue of work does, by the time of the first entry and then by `requestId`, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last row. It answers `{"directTopUps":[…],"nextAfter":…,"total":…}`, `nextAfter` null on the last page and `total` the items of the whole list that `olderThanSeconds` keeps. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`. Decision [0113](decisions/archive/0.17.0/0113-a-direct-top-up-that-stays-in-its-clearing-account-is-listed-and-a-person-settles-it-once-with-evidence.md).

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `olderThanSeconds` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `directTopUps[].ageSeconds` | `int64` |
| `directTopUps[].amount` | `int64` |
| `directTopUps[].membershipId` | `string, null` |
| `directTopUps[].openedAt` | `string` |
| `directTopUps[].requestId` | `string` |
| `nextAfter` | `string` |
| `total` | `int64` |

### GET `/ledger/commands/{scope}/{businessId}`

`GET /ledger/commands/{scope}/{businessId}` answers what the ledger recorded for one command, so that a caller that lost the answer, because a process or the network died after the commit, learns the result without sending the command again. The gateway does not route it. Only the services that `backend/libs/common/callers.json` names for it may ask. Any other caller gets 403: `CALLER_NOT_ALLOWED` where identities are proven, `SERVICE_NOT_NAMED` or `COMMANDS_NOT_FOR_THIS_SERVICE` where they are declared. A service asks only for its own commands: a command recorded with another caller, a service or a member of staff, is refused with 403 `COMMAND_OF_ANOTHER_CALLER`. `scope` is the name of a scope of `ledger_command`: `CHANGE` for a change of a wallet under its request id, and `REVERSAL`, `PAYOUT`, `PAYOUT_CONFIRMATION`, `TRANSFER_CONFIRMATION`, `PAYMENT_REFUND`, `PAYMENT_REFUND_VOID`, `BANK_CLAIM_ANSWER`, `BANK_CLAIM_PAID_TWICE`, `BANK_CLAIM_RECOVERY`, `ADJUSTMENT`, `DIRECT_TOP_UP_SETTLEMENT`, `HOLD` and `HOLD_END`. Another scope, or a business id that is not 1 to 200 letters, digits, `-`, `_` or `:`, is refused with 400 `INVALID_COMMAND_IDENTITY`. A command the ledger holds no record of is answered 200 with `known` false and no other field. `known` false says only that no record is committed when the question is read. It is not a final answer: the command may still be on its way or inside a transaction that has not committed, and a command committed before release 0.18.0 has no record, because `ledger_command` began then. A caller never takes `known` false for a failure. It sends the same command again under the same identity, which answers the first result when the command was applied, applies it once when it was not, and moves nothing twice. A record is kept for good, see decision 0118. `checked` holds the values the ledger checked a command against and kept out of its fingerprint, and is null for a command that has none: a payout has `{"fee":<fee>}`, the fee it was sent with and checked against, and none when it was sent without a fee, because then no fee is compared, see decision [0146](decisions/archive/0.19.0/0146-a-payout-keeps-the-fee-it-was-checked-against-outside-its-fingerprint.md). Only the first record of a command writes it, so a repeat does not change it. The answer of a scope is only that scope: a payment voided later still answers `SUCCEEDED` under `CHANGE`, and the void is the record under `REVERSAL` with the same business id.

Request body: none

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `scope` | string | yes |
| `businessId` | string | yes |
| `known` | boolean | yes |
| `operation` | string | no |
| `caller` | string | no |
| `result` | string | no |
| `entryKeys` | list of string | no |
| `checked` | object | no |
| `recordedAt` | instant | no |
| `resultAt` | instant | no |

### GET `/ledger/holds/{holdKey}`

`GET /ledger/holds/{holdKey}` answers one hold, and 404 `HOLD_NOT_FOUND` when no hold has that key. The gateway does not route it. `remaining` is `authorized` less `captured` and `released`, and it is what the hold still sets aside. `endedAt`, `endedBy` and `endedReason` are null while the hold is `OPEN`, and `entryKey` names the ledger entry of a hold that is `CAPTURED`. A round of money-service, see [observability.md](observability.md), ends the open holds past `expiresAt`: such a hold becomes `EXPIRED` with `released` equal to what remained, `money-service` as `endedBy` and `EXPIRED_PAST_ITS_TIME` as `endedReason`, and what it set aside is available again. A hold that another transaction is ending is left to that transaction, so one hold ends once whichever instance takes it.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `authorized` | integer | yes |
| `captured` | integer | yes |
| `released` | integer | yes |
| `remaining` | integer | yes |
| `status` | one of OPEN, CAPTURED, RELEASED, EXPIRED | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | yes |
| `counterLines[].amount` | integer | yes |
| `expiresAt` | instant | yes |
| `openedAt` | instant | yes |
| `openedBy` | string | yes |
| `endedAt` | instant | no |
| `endedBy` | string | no |
| `endedReason` | string | no |
| `entryKey` | string | no |

### GET `/ledger/merchants`

`GET /ledger/merchants` answers the payables, the open payouts, the confirmed payouts and the receivable of each merchant and the fee revenue. Only payment-service calls it.

`GET /ledger/merchants` answers the ledger of each merchant for the reconciliation of each merchant in payment-service: `feeRevenue`, the balance of the fee revenue, and for each merchant with an account or a payout in the ledger `merchantId`, `payables`, the balance of `MERCHANT_PAYABLES:<merchantId>`, `openPayouts`, the payouts recorded and not confirmed, and `confirmedPayouts`, the payouts recorded and confirmed, all in their own sign, `refunds`, the number of refund entries that took a share from its payables or its receivable, and `receivable`, the balance of `MERCHANT_RECEIVABLES:<merchantId>`, what the merchant owes for refunds after its payouts. `upTo` counts only the entries of the payments up to that payment id, read from the keys `payment-<id>-decrease`, `payout:<id>`, `confirmed:payout:<id>`, `opening:payment:<id>` and `refund:<id>:<refundId>`, and an entry whose key names no payment always counts. The merchants come by their number, `size` at a time, 200 when it is not sent and 1000 at most, after the number `after`, and `nextAfter` is the `after` of the next page or null on the last page. It reads every number in one read-only `REPEATABLE READ` transaction. A bad `size` or `after` answers 400 `INVALID_PAGE`, and a bad `upTo` answers 400 `INVALID_PAYMENT_ID`. Only payment-service calls it, see decision [0068](decisions/archive/0.14.0/0068-the-payments-of-each-merchant-are-reconciled-against-the-ledger-and-the-payouts.md).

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

### GET `/ledger/entries-not-posted`

`GET /ledger/entries-not-posted` lists for staff the entries the code built that could not be posted and that no staff member closed, the one met last first. Each is a defect of the service: its request answered 500 `ENTRY_NOT_POSTABLE`, and nothing was recorded. `reason` is one of `WITHOUT_A_KEY`, `FEWER_THAN_TWO_LINES`, `A_LINE_OF_ZERO`, `A_LINE_OUT_OF_RANGE`, `AN_ACCOUNT_THAT_IS_NOT_ONE`, `NOT_BALANCED` and `KEY_OF_ANOTHER_ENTRY`, an entry whose key another entry of other lines holds. `metAt` is the method and the path of the request. A row kept from 0.21.0 or before can hold `recharge saga:` and the effect of a step instead. `times` counts how often the same entry was met at the same place. `entries` carries at most 200, and `more` is true when there are more.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `entries` | list of object | yes |
| `entries[].defectId` | integer | yes |
| `entries[].entryKey` | string | yes |
| `entries[].reason` | string | yes |
| `entries[].metAt` | string | yes |
| `entries[].times` | integer | yes |
| `entries[].firstAt` | instant | yes |
| `entries[].lastAt` | instant | yes |
| `more` | boolean | yes |

### GET `/ledger/open-holds`

`GET /ledger/open-holds` lists the holds that are `OPEN` for staff, the one whose `expiresAt` is earliest first, so the holds past their time that no round expired come first. `holds` carries at most 200, and `more` is true when more are open than it carries. `accountType`, `WALLET` or `MERCHANT_PAYABLES`, keeps the holds on that kind of account, because a member and a merchant can have the same number, and another value answers 400 `INVALID_OWNER_OF_HOLDS`. `accountOwner`, sent once as the number of a member, keeps only the holds of that member, and anything else answers 400 `INVALID_OWNER_OF_HOLDS`. Each hold is as `GET /ledger/holds/{holdKey}` answers it, with `pastItsTime`, which is true once `expiresAt` has passed.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holds` | list of object | yes |
| `holds[].holdKey` | string | yes |
| `holds[].accountType` | string | yes |
| `holds[].accountOwner` | string | yes |
| `holds[].currency` | string | yes |
| `holds[].authorized` | integer | yes |
| `holds[].captured` | integer | yes |
| `holds[].released` | integer | yes |
| `holds[].remaining` | integer | yes |
| `holds[].status` | OPEN | yes |
| `holds[].counterLines` | list of object | yes |
| `holds[].counterLines[].accountType` | string | yes |
| `holds[].counterLines[].accountOwner` | string | yes |
| `holds[].counterLines[].amount` | integer | yes |
| `holds[].expiresAt` | instant | yes |
| `holds[].openedAt` | instant | yes |
| `holds[].openedBy` | string | yes |
| `holds[].pastItsTime` | boolean | yes |
| `more` | boolean | yes |

### GET `/ledger/payout-control`

`GET /ledger/payout-control` answers the control row of the payouts, its `incarnation` and `revision`, and the blocks that are open, the oldest first, read in one snapshot. Only payment-service calls it, the gateway does not route it, a call that names no service answers 403 `SERVICE_NOT_NAMED` and another service 403 `PAYOUT_CONTROL_NOT_FOR_THIS_SERVICE`. A block has the `scope` `GLOBAL`, every payout, or `MERCHANT` with its `merchantId`, and one `cause`: `STAFF`, a stop by a staff member, `LEDGER`, a reconciliation of the ledger that found a mismatch, or `EVIDENCE_GAP`, a reconciliation that did not complete. `staff`, `reasonCode`, `reason` and `reference` are those of the command that opened a block of staff, and null for the other causes. `lastObservedRevision` is the revision of the last command or finding kept on the block. `enforcedSince` is set in a new database and by the handover of 0.21.0. While it is null, every new entry of `POST /ledger/payouts` is refused. Once it is set, a new entry is refused while a block of every payout or of its merchant is open, while a scheduled reconciliation runs past its deadline, counted in `runsPastTheirDeadline`, and while `evidenceReadAt` is older than `evidenceMaxAgeSeconds`. `evidenceReadAt` is the read of the latest completed reconciliation that saw this incarnation with the algorithm of `algorithmVersion`, null while there is none. `imported` lists the stops of payment-service that the handover of 0.21.0 imported onto a block, each with the `commandKey` of its import and the `source` it sent, also on a block that a run or a staff member opened before, and is left out of a block without one. `activation` is the record of the handover of 0.21.0, null in a database that needed none. 503 `PAYOUT_CONTROL_NOT_READ` says that the control row is missing, see decision 0174.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `incarnation` | string | yes |
| `revision` | integer | yes |
| `algorithmVersion` | integer | yes |
| `enforcedSince` | instant | no |
| `evidenceMaxAgeSeconds` | integer | no |
| `evidenceReadAt` | instant | no |
| `runsPastTheirDeadline` | integer | yes |
| `blocks` | list of object | yes |
| `blocks[].blockId` | integer | yes |
| `blocks[].scope` | GLOBAL, MERCHANT | yes |
| `blocks[].merchantId` | string | no |
| `blocks[].cause` | STAFF, LEDGER, EVIDENCE_GAP | yes |
| `blocks[].openedAt` | instant | yes |
| `blocks[].openedRevision` | integer | yes |
| `blocks[].lastObservedRevision` | integer | yes |
| `blocks[].staff` | string | no |
| `blocks[].reasonCode` | string | no |
| `blocks[].reason` | string | no |
| `blocks[].reference` | string | no |
| `blocks[].imported` | list of object | no |
| `blocks[].imported[].commandKey` | string | yes |
| `blocks[].imported[].source` | object | yes |
| `activation` | object | no |
| `activation.activationKey` | string | no |
| `activation.cutoverId` | string | no |
| `activation.sourceDigest` | string | no |
| `activation.environment` | string | no |
| `activation.incarnation` | string | no |
| `activation.activationRevision` | integer | no |
| `activation.runId` | integer | no |
| `activation.evidenceMaxAgeSeconds` | integer | no |
| `activation.activatedAt` | instant | no |

### GET `/ledger/payout-control/commands/{commandKey}`

`GET /ledger/payout-control/commands/{commandKey}` answers the receipt that money-service kept for one command of the payout control: a stop, a lift, a lift by a reconciliation or an import. Only payment-service calls it, with the refusals of the caller of [`GET /ledger/payout-control`](#get-ledgerpayout-control). payment-service reads it when the answer to a command was lost, before it sends anything else. A key that is not 1 to 64 letters, digits, `-` or `_` answers 400 `INVALID_COMMAND_KEY`, and a key under which nothing was kept 404 `PAYOUT_COMMAND_NOT_FOUND`: a command that answered 503 `PAYOUT_COMMAND_NOT_COMMITTED` kept nothing.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `commandKey` | string | yes |
| `operation` | STOP, LIFT, LEDGER_LIFT, IMPORT | yes |
| `blockId` | integer | no |
| `outcome` | string | yes |
| `scope` | GLOBAL, MERCHANT | no |
| `merchantId` | string | no |
| `cause` | STAFF, LEDGER, EVIDENCE_GAP | no |
| `incarnation` | string | yes |
| `revision` | integer | yes |
| `runId` | integer | no |

### GET `/ledger/payout-progress/batches`

`GET /ledger/payout-progress/batches` lists the [batches of the payouts](flow-states.md#batches-of-the-payouts) and the [drafts](flow-states.md#the-draft-of-a-batch) that are not made yet, the newest first, with how far each is. The Payout batches page of the admin console reads it. Every staff role may, the gateway checks the role, and the route is there whatever the switches say, with an empty list before the first batch. A draft that was dropped leaves the list once its payments are released.

`size` is 1 to 200 and 50 when it is not sent, and `after` is the `nextAfter` of the page before, which is null on the last page. `stuck=true` lists only what nothing moves on by itself: a held batch, a draft that stopped and a returned batch whose payments no later batch has taken. `takenAgain` says of a returned batch that every payment of it is in a later batch, or in a draft of one, and is false for every other batch. `merchantWaitsFor` is the reason in `payout_batch_wait` of the merchant of a returned batch that is not taken again, `RETURN_NOT_ON_THE_STATEMENT` or `NEW_ACCOUNT_NEEDED` among them, and null otherwise or while the merchant was not asked about since. Another value answers 400 `INVALID_BATCHES_ASKED`.

`stage` is the last step the batch reached and `since` when it did. A hold goes before everything else, and a return before the end of the batch. `AT_THE_BANK` is a granted batch without a proven end, and `CONFIRMING` a moved one whose payments the ledger still confirms. `payments` and `amount` are those the batch was closed with, and `draft.payments` and `work[].payments` say how far the making and the work on the payments are. No payment is counted for the answer. Whether the payments are settled is the fact of payment-service, see [`GET /payment/payout-progress/batches`](#get-paymentpayout-progressbatches). When the ledger could not be read the answer is 503 `PAYOUT_PROGRESS_NOT_READ`.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `stuck` | `boolean` | no |
| `size` | `int32` | no |
| `after` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `batches` | `list of object` |
| `batches[].amount` | `int64` |
| `batches[].batchId` | `string` |
| `batches[].closedAs` | `one of MOVED, REFUSED, CANCELLED` |
| `batches[].closedAt` | `instant, null` |
| `batches[].currency` | `string` |
| `batches[].draft` | `object` |
| `batches[].draft.amount` | `int64` |
| `batches[].draft.droppedAt` | `instant, null` |
| `batches[].draft.droppedBecause` | `string, null` |
| `batches[].draft.emptiedAt` | `instant, null` |
| `batches[].draft.payments` | `int64` |
| `batches[].draft.queuedAt` | `instant` |
| `batches[].draft.sealedAt` | `instant, null` |
| `batches[].draft.servedAt` | `instant` |
| `batches[].draft.stoppedAt` | `instant, null` |
| `batches[].draft.stoppedAtPayment` | `string, null` |
| `batches[].draft.stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `batches[].grantedAt` | `instant, null` |
| `batches[].held` | `object, null` |
| `batches[].held.number` | `int64` |
| `batches[].held.reason` | `one of TOLD_BY_BANKING, ANOTHER_OUTCOME, NUMBER_OF_ANOTHER_EVIDENCE, PAYOUTS_DO_NOT_MATCH` |
| `batches[].held.since` | `instant` |
| `batches[].held.toldKind` | `string, null` |
| `batches[].held.toldNumber` | `string, null` |
| `batches[].madeAt` | `instant, null` |
| `batches[].merchantId` | `string` |
| `batches[].merchantWaitsFor` | `string, null` |
| `batches[].ofTheAccount` | `boolean, null` |
| `batches[].payments` | `int64` |
| `batches[].payoutDay` | `date` |
| `batches[].returnNumber` | `string, null` |
| `batches[].returnedAt` | `instant, null` |
| `batches[].since` | `instant` |
| `batches[].stage` | `one of HELD, DRAFT_STOPPED, DRAFT_DROPPED, DRAFT_FILLING, MADE, AT_THE_BANK, CONFIRMING, CONFIRMED, REFUSED, CANCELLED, NOT_SENT, RETURNED` |
| `batches[].stuck` | `boolean` |
| `batches[].takenAgain` | `boolean` |
| `batches[].transactionNumber` | `string, null` |
| `batches[].work` | `list of object` |
| `batches[].work[].amount` | `int64` |
| `batches[].work[].doneAt` | `instant, null` |
| `batches[].work[].kind` | `one of CONFIRMATION, REVERSAL, RELEASE` |
| `batches[].work[].payments` | `int64` |
| `batches[].work[].queuedAt` | `instant` |
| `batches[].work[].servedAt` | `instant` |
| `batches[].work[].state` | `one of WAITING, DONE, STOPPED` |
| `batches[].work[].stoppedAt` | `instant, null` |
| `batches[].work[].stoppedAtPayment` | `string, null` |
| `batches[].work[].stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `nextAfter` | `string, null` |

### GET `/ledger/payout-progress/batches/{batchId}`

`GET /ledger/payout-progress/batches/{batchId}` answers one batch or draft as the list does, also a draft that was dropped, with what the [statement of the bank](flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request) says of it. `statement` is null while the matching has not started. Otherwise it has `MOVEMENT`, and `RETURN` once the money came back. `MATCHED` names the `day` of the statement, `CHANGED_AFTER_THE_MATCH` says that the bank changed or withdrew the line later, `LINE_WITHOUT_AN_ENTRY` that only the bank knows the transfer, and `NOT_YET` that no line is there. An id that no batch and no draft has answers 404 `PAYOUT_BATCH_NOT_FOUND`.

`held` is the earliest hold that is open, and `held.number` its number among the holds of the batch. `release` is null for a batch without an open hold and without a request to release one. Otherwise `release.holds` counts the open holds and `release.throughHold` is the number of the last hold, which a [request to release them](#post-ledgerpayout-progressbatchesbatchidhold-release) would name. `release.unmet` lists what the ledger cannot prove now, in the codes of that request, and is empty when a release can be asked for. `release.statementsThrough` is the last day whose statement a `REFUSED` or `CANCELLED` batch waits for, as `YYYY-MM-DD` in the business zone, and null for a batch that moved or has no outcome and while the bank holidays that decide the day are not listed. The ledger reads the statements for `unmet` only while a hold is open. `release.closesAs` is `CANCELLED` when a release would close this batch, which is open, as cancelled, and null otherwise. `release.asked` is the request that waits for its approval or is approved and not carried out yet, with the hold it had seen.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `batch` | `object` |
| `batch.amount` | `int64` |
| `batch.batchId` | `string` |
| `batch.closedAs` | `one of MOVED, REFUSED, CANCELLED` |
| `batch.closedAt` | `instant, null` |
| `batch.currency` | `string` |
| `batch.draft` | `object` |
| `batch.draft.amount` | `int64` |
| `batch.draft.droppedAt` | `instant, null` |
| `batch.draft.droppedBecause` | `string, null` |
| `batch.draft.emptiedAt` | `instant, null` |
| `batch.draft.payments` | `int64` |
| `batch.draft.queuedAt` | `instant` |
| `batch.draft.sealedAt` | `instant, null` |
| `batch.draft.servedAt` | `instant` |
| `batch.draft.stoppedAt` | `instant, null` |
| `batch.draft.stoppedAtPayment` | `string, null` |
| `batch.draft.stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `batch.grantedAt` | `instant, null` |
| `batch.held` | `object, null` |
| `batch.held.number` | `int64` |
| `batch.held.reason` | `one of TOLD_BY_BANKING, ANOTHER_OUTCOME, NUMBER_OF_ANOTHER_EVIDENCE, PAYOUTS_DO_NOT_MATCH` |
| `batch.held.since` | `instant` |
| `batch.held.toldKind` | `string, null` |
| `batch.held.toldNumber` | `string, null` |
| `batch.madeAt` | `instant, null` |
| `batch.merchantId` | `string` |
| `batch.merchantWaitsFor` | `string, null` |
| `batch.ofTheAccount` | `boolean, null` |
| `batch.payments` | `int64` |
| `batch.payoutDay` | `date` |
| `batch.returnNumber` | `string, null` |
| `batch.returnedAt` | `instant, null` |
| `batch.since` | `instant` |
| `batch.stage` | `one of HELD, DRAFT_STOPPED, DRAFT_DROPPED, DRAFT_FILLING, MADE, AT_THE_BANK, CONFIRMING, CONFIRMED, REFUSED, CANCELLED, NOT_SENT, RETURNED` |
| `batch.stuck` | `boolean` |
| `batch.takenAgain` | `boolean` |
| `batch.transactionNumber` | `string, null` |
| `batch.work` | `list of object` |
| `batch.work[].amount` | `int64` |
| `batch.work[].doneAt` | `instant, null` |
| `batch.work[].kind` | `one of CONFIRMATION, REVERSAL, RELEASE` |
| `batch.work[].payments` | `int64` |
| `batch.work[].queuedAt` | `instant` |
| `batch.work[].servedAt` | `instant` |
| `batch.work[].state` | `one of WAITING, DONE, STOPPED` |
| `batch.work[].stoppedAt` | `instant, null` |
| `batch.work[].stoppedAtPayment` | `string, null` |
| `batch.work[].stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `statement` | `list of object, null` |
| `statement[].day` | `date, null` |
| `statement[].state` | `one of MATCHED, CHANGED_AFTER_THE_MATCH, AMBIGUOUS, AMOUNT_MISMATCH, SOURCE_INCOMPLETE, LINE_WITHOUT_AN_ENTRY, NOT_YET` |
| `release` | `object, null` |
| `release.asked` | `object, null` |
| `release.asked.approvalId` | `int64` |
| `release.asked.askedAt` | `instant` |
| `release.asked.status` | `one of WAITING, APPROVED` |
| `release.asked.throughHold` | `int64` |
| `release.holds` | `int64` |
| `release.throughHold` | `int64, null` |
| `release.unmet` | `list of string` |
| `statement[].step` | `one of MOVEMENT, RETURN` |

### GET `/ledger/payout-progress/batches/{batchId}/holds`

`GET /ledger/payout-progress/batches/{batchId}/holds` lists every hold the ledger ever kept for one batch, the newest first, the open ones and the ones that ended. It pages as [`GET /ledger/payout-progress/batches/{batchId}/rechecks`](#get-ledgerpayout-progressbatchesbatchidrechecks) does. Every staff role may read it. An id that no batch and no draft has answers 404 `PAYOUT_BATCH_NOT_FOUND`, and 503 `PAYOUT_PROGRESS_NOT_READ` says that the ledger could not be read.

`number` counts the holds of the batch from 1. `reason`, `toldKind` and `toldNumber` are those of [the evidence](#post-ledgerpayout-batchesevidence) that led to the hold, and `toldHold` is the number banking-service gave the hold it sent. `endedBecause` is `RELEASED` for a hold that [two people released](#post-ledgerpayout-progressbatchesbatchidhold-release), `CHECKED_AGAIN` for one that a [check](#post-ledgerpayout-progressbatchesbatchidrecheck) ended and `TAKEN_OVER_BY_THE_BANK` for a hold of a stop that gave way to one for what the bank said. `release` names the approval that released the hold and the last hold that approval had seen, with the two staff members, who are null for a caller that names no staff member.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `batchId` | `string` | yes |

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `size` | `int32` | no |
| `before` | `int64` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `holds` | `list of object` |
| `holds[].endedAt` | `instant, null` |
| `holds[].endedBecause` | `one of RELEASED, CHECKED_AGAIN, TAKEN_OVER_BY_THE_BANK` |
| `holds[].number` | `int64` |
| `holds[].reason` | `one of TOLD_BY_BANKING, ANOTHER_OUTCOME, NUMBER_OF_ANOTHER_EVIDENCE, PAYOUTS_DO_NOT_MATCH` |
| `holds[].release` | `object, null` |
| `holds[].release.approvalId` | `int64` |
| `holds[].release.approvedBy` | `string, null` |
| `holds[].release.requestedBy` | `string, null` |
| `holds[].release.throughHold` | `int64` |
| `holds[].since` | `instant` |
| `holds[].toldHold` | `int64, null` |
| `holds[].toldKind` | `string, null` |
| `holds[].toldNumber` | `string, null` |
| `nextBefore` | `int64, null` |

### GET `/ledger/payout-progress/batches/{batchId}/payments`

`GET /ledger/payout-progress/batches/{batchId}/payments` lists the payments of a batch by their number, in pages as the list of the batches. `sent` is what the batch sends for the payment. `CONFIRMED` and `RETURNED` follow the work of the batch, and `RELEASED` is a payment that a later batch may take. While a stopped work is [checked again](#post-ledgerpayout-progressbatchesbatchidrecheck) its payments read as before the work, until the check has passed them. Their entries stay.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `size` | `int32` | no |
| `after` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string, null` |
| `payments` | `list of object` |
| `payments[].paymentId` | `string` |
| `payments[].sent` | `int64` |
| `payments[].state` | `one of WAITING, CONFIRMED, RETURNED, RELEASED` |

### GET `/ledger/payout-progress/batches/{batchId}/rechecks`

`GET /ledger/payout-progress/batches/{batchId}/rechecks` lists the [checks that staff asked for](#post-ledgerpayout-progressbatchesbatchidrecheck) of one batch or draft, the newest first. It pages as [`GET /money/approvals`](#get-moneyapprovals) does, `before` being the `nextBefore` of the page before, and another `size` or `before` answers 400 `INVALID_PAGE`. Every staff role may read it. `staff` is null for a caller that names no staff member. An id that no batch and no draft has answers 404 `PAYOUT_BATCH_NOT_FOUND`, and 503 `PAYOUT_PROGRESS_NOT_READ` says that the ledger could not be read.

`stoppedAt`, `stoppedBecause`, `stoppedAtPayment`, `payments` and `amount` are the stop that was checked again and how far the work was then. `outcome` is `CHECKING` while the job has not ended it, `PASSED` once every payment was as recorded, `STOPPED_AGAIN` when it stopped once more and `DROPPED` for a draft that was given up instead. `heldSince` and `holdEndedAt` are those of the hold that the check ended, and null when it ended none.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `size` | `int32` | no |
| `before` | `int64` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64, null` |
| `rechecks` | `list of object` |
| `rechecks[].amount` | `int64` |
| `rechecks[].askedAt` | `instant` |
| `rechecks[].heldSince` | `instant, null` |
| `rechecks[].holdEndedAt` | `instant, null` |
| `rechecks[].kind` | `one of DRAFT, CONFIRMATION, REVERSAL, RELEASE` |
| `rechecks[].outcome` | `one of CHECKING, PASSED, STOPPED_AGAIN, DROPPED` |
| `rechecks[].payments` | `int64` |
| `rechecks[].reason` | `string` |
| `rechecks[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `rechecks[].recheckId` | `int64` |
| `rechecks[].reference` | `string, null` |
| `rechecks[].requestKey` | `string` |
| `rechecks[].staff` | `string, null` |
| `rechecks[].stoppedAt` | `instant` |
| `rechecks[].stoppedAtPayment` | `string, null` |
| `rechecks[].stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |

### GET `/ledger/open-items`

`GET /ledger/open-items` lists the open items of one clearing or suspense account, oldest first. `account` is `BANK_TRANSFER_CLEARING`, `DIRECT_TOP_UP_CLEARING` or `RECHARGE_SUSPENSE`, sent once, and anything else answers 400 `INVALID_ACCOUNT_OF_OPEN_ITEMS`. An open item is an owner of that account whose lines do not add up to 0, with `accountType`, `accountOwner`, `currency`, `amount`, where a debit is positive, `openedAt`, the time of its first entry, and `ageSeconds`. Two items in opposite directions cancel in the balance that `GET /ledger/reconciliation` answers for the account, and both are listed here. `olderThanSeconds` keeps only the items open for at least that long, and 0, the default, keeps every item, and anything but one whole number from 0 answers 400 `INVALID_AGE`. It pages as every queue of work does, by `openedAt`, then by `currency` and then by `accountOwner`, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the key of the last item. It answers `{"openItems":[…],"nextAfter":…,"total":…}`, `nextAfter` null on the last page and `total` the items of the account that `olderThanSeconds` keeps. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `account` | `string` | yes |
| `after` | `string` | no |
| `olderThanSeconds` | `int64` | no |
| `size` | `int32` | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `openItems[].accountType` | string | yes |
| `openItems[].accountOwner` | string | yes |
| `openItems[].currency` | string | yes |
| `openItems[].amount` | integer | yes |
| `openItems[].openedAt` | string | yes |
| `openItems[].ageSeconds` | integer | yes |
| `nextAfter` | string | no |
| `total` | integer | yes |

### GET `/ledger/payouts/single-grant-closure`

`GET /ledger/payouts/single-grant-closure` says whether [the single grant is closed](flow-states.md#the-closure-of-the-single-grant), by whom and when, and whether the staff stopped every payout. It changes nothing. Only payment-service with a proven identity reads it, for [the closure of the old payouts](#get-paymentold-payoutsclosure). Every other caller gets 403, and the gateway does not route it. It answers whether `MONEY_PAYOUT_DISPATCH_GRANTS` is on or off. When the database could not be read the answer is 503.

- `closed` false comes without the values of a row: a grant for one payment can still be reserved.
- With `closed` true come the values of the row. `refused` counts the requests for a single grant that were turned away since, and `lastRefusedAt` and `lastRefusedAttemptKey` name the last of them, null when none was.
- `payoutsStoppedByTheStaff` is true while a block of the staff on every payout is open. A block of one merchant and a block the ledger opened itself do not count. It is read without a lock, so only the answer of [the closure](#post-ledgerpayoutssingle-grant-closure) decides.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `closed` | `boolean` |
| `closedAt` | `instant` |
| `reasonCode` | `string` |
| `reference` | `string or null` |
| `service` | `string` |
| `staff` | `string` |
| `lastRefusedAt` | `instant or null` |
| `lastRefusedAttemptKey` | `string or null` |
| `payoutsStoppedByTheStaff` | `boolean` |
| `refused` | `int64` |

### GET `/ledger/payment-entries`

`GET /ledger/payment-entries` walks the entries the journal got since a place, and answers those that are of the debit of a payment in `entries` and those that are of a refund in `refundEntries`, so that payment-service can find one it knows nothing of. The gateway does not route it, and only payment-service may ask: any other caller gets 403 `PAYMENTS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It changes no row, so it is safe to ask again, but it is no pure read: each page commits one small message to the write-ahead log of the database, see below, and a server that only reads, such as a standby, cannot answer it. The [check of the payments against the ledger](flow-states.md#check-of-the-payments-against-the-ledger) walks with it, and asks for one entry again with the transaction of the entry as `after` and the next number as `until`. Each settlement run of payment-service walks with it too, from a place of its own, and uses only the entries of `payoutEntries` whose key begins with `returned:payout:`, see [Settlement and payout](flow-states.md#settlement-and-payout).

An entry is of a payment when its key is that of the debit of a payment, `payment-<number>-decrease`, whatever its lines are, or when it takes from a wallet and gives to a merchant or to the fee revenue, whatever its key is. An entry with such lines under another key is left out and counted in `ofAnotherFlow` when it is the capture of a hold or an adjustment and its command names it. When that link is broken, the entry is answered.

An entry is of a refund when its key is `refund:<number>:<number>`, whatever its lines are, or when it takes from a merchant, its payables or its receivables, or from the fee revenue and gives to a wallet, whatever its key is, as when `POST /money/refund` takes back the whole debit of a payment. An adjustment with such lines is left out and counted in `ofAnotherFlow` in the same way. No entry is in both lists: one that is of a payment by the rule above is in `entries` only, also when its key is that of a refund.

`payoutEntries` holds the entries whose key is one the ledger gives to a payout, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)): `payout:<paymentId>`, `confirmed:payout:<paymentId>`, `returned:payout:<paymentId>`, `confirmed:payout:<paymentId>:again:<requestId>` for a second transfer of the bank, and `recovered:<requestId>` when a bank claim says that the request was such a second transfer. `paymentId` is the payment the key names, or the one of the claim. It is `null` when the key begins like one of these and names no payment, such as `payout:seven`, or when the claim names none, so that such an entry is told and not passed over. The ledger does not look whether the payment exists, and tells `payout:0` with the `paymentId` `0`. Only the key decides, whatever the lines are, so an entry can be here and in `entries` or `refundEntries` at once. The list changes nothing else of the answer: `entries`, `refundEntries`, `ofAnotherFlow` and the four counts are what they are without it, an entry of a payout that is in neither of the two lists is not in `ofAnotherFlow`, and no count says how many entries of payouts the page must hold. A caller that does not know the field reads the page as before. A money-service before 0.23.0 does not send the field, which is not the same as an empty list: its pages say nothing about payouts.

The walk goes in the order of the transactions that posted the entries, `postingXid`, and of the keys within one transaction. A place in it is a string that the caller keeps and sends back:

- `until` ends the walk before a transaction. Without it the ledger takes the oldest transaction that is still running, `watermark`, so every entry before it is there and none can still arrive. Every page answers the `until` it used, and a walk sends the one of its first page with every later one.
- `after` is where a page starts: the `next` of the page before or, for the next walk, the `until` of the last one. Without it the walk starts at the first entry.
- `next` is `null` on the last page.

A place outlives a crash of the database. A transaction that rolled back can leave no trace on the disk, and after a crash the server gives its id again, to an entry that a place told before would already be past. So each page first takes the oldest transaction still running, then waits until a transaction that got its id later is on the disk, and answers no bound after the first one. It does so on every page and not only on the first, so that it also holds for an `until` the caller did not get from a page. `watermark` is that same bound. Keep only a place this endpoint told: the `watermark` of another endpoint does not have this guarantee.

A transaction that stays open holds `until` back. The entries that came after it wait for a later walk, and none is passed over. A page of such a walk can be empty, with the same `until` as before.

Transaction ids are numbers of up to 64 bits and are sent as strings of digits. Compare them as numbers and not as text.

`size` is how many entries of the journal a page reads, from 1 to 1000 and 500 when it is not sent, so a page can hold fewer entries, none included, while `next` is not `null`. A place or a size that is not well formed, a parameter sent twice, another parameter, an `until` that names an entry and an `until` before `after` answer 400 `INVALID_PAGE`.

409 `LEDGER_WENT_BACK` says that the ledger is behind the walk, so that a ledger that was restored is not read as one without new entries. `after` or `until` is later than the oldest transaction still running, or the journal has an entry of a transaction the server never ran, as after a dump was loaded into a new server. In the second case a walk without `after` gets the same answer, until the ids of the server pass those of the journal. An answer of 200 does not prove that the ledger was not restored: the ids may have passed the place since. `incarnation` is the one of the [payout control](runbooks/payout-control-incarnation.md), which an operator replaces after a restore.

The caller keeps `incarnation` with its place and follows one rule. After a single 409 `LEDGER_WENT_BACK`, or when `incarnation` differs from the one it kept, it gives up every place it kept, for good, and compares again from the start, without `after`. It never sends the old place again: once the ids of the server pass it, the same request answers 200 and leaves out what was posted in between. While a walk without `after` also gets 409, there is no walk, and [the runbook](runbooks/money-migrations.md#the-walk-of-the-new-entries) says what an operator does.

A page is read in one transaction that sees one state of the ledger, and tells what a caller needs to see that nothing was left out:

- `after` is the place the caller sent, `null` when it sent none.
- `read` is how many entries of the journal the page read, before it left any out.
- `counted` is how many entries the journal has from `after` up to `next`, or up to `until` when `next` is `null`. The ledger counts them with a query of its own, so a page that lost or repeated entries shows. It does not show a rule that takes an entry for the wrong flow, which both queries share, nor an `after` that is not the one the caller meant: compare the `after` of the answer with the place that was kept.
- `countedOfPayments` is how many of the counted ones are of a payment and not of another flow, which is how many `entries` must hold.
- `countedOfRefunds` is the same for `refundEntries`.
- `entriesWithoutATransactionId` is `true` when the journal has entries from before 0.21.0, which carry no transaction id. No page reads or counts them, see the [limitations](limitations.md#money-service).

`lines` shows at most 4 lines of an entry, and `lineCount` tells how many there are. An entry with the key of a payment or of a refund and no line to or from a merchant or the fee revenue may be of another flow, so its `lines` is empty.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |
| `until` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `after` | `string` |
| `counted` | `int64` |
| `countedOfPayments` | `int64` |
| `countedOfRefunds` | `int64` |
| `entries` | `list of object` |
| `entries[].entryKey` | `string` |
| `entries[].lineCount` | `int64` |
| `entries[].lines` | `list of object` |
| `entries[].lines[].accountOwner` | `string` |
| `entries[].lines[].accountType` | `string` |
| `entries[].lines[].amount` | `int64` |
| `entries[].lines[].currency` | `string` |
| `entries[].postingXid` | `string` |
| `entries[].recordedAt` | `instant` |
| `entriesWithoutATransactionId` | `boolean` |
| `incarnation` | `string` |
| `next` | `string` |
| `ofAnotherFlow` | `int32` |
| `payoutEntries` | `list of object` |
| `payoutEntries[].entryKey` | `string` |
| `payoutEntries[].lineCount` | `int64` |
| `payoutEntries[].lines` | `list of object` |
| `payoutEntries[].lines[].accountOwner` | `string` |
| `payoutEntries[].lines[].accountType` | `string` |
| `payoutEntries[].lines[].amount` | `int64` |
| `payoutEntries[].lines[].currency` | `string` |
| `payoutEntries[].paymentId` | `string` |
| `payoutEntries[].postingXid` | `string` |
| `payoutEntries[].recordedAt` | `instant` |
| `read` | `int32` |
| `refundEntries` | `list of object` |
| `refundEntries[].entryKey` | `string` |
| `refundEntries[].lineCount` | `int64` |
| `refundEntries[].lines` | `list of object` |
| `refundEntries[].lines[].accountOwner` | `string` |
| `refundEntries[].lines[].accountType` | `string` |
| `refundEntries[].lines[].amount` | `int64` |
| `refundEntries[].lines[].currency` | `string` |
| `refundEntries[].postingXid` | `string` |
| `refundEntries[].recordedAt` | `instant` |
| `until` | `string` |
| `watermark` | `string` |

### GET `/ledger/reconciliation`

`GET /ledger/reconciliation` compares the accounts of the ledger with the wallets.

`GET /ledger/reconciliation` answers `bank`, `wallets`, `merchantPayables`, `merchantReceivables`, `merchantWriteOffExpense` and `feeRevenue`, the balance of each kind of account in its own sign, `walletBalances`, the sum of the `wallet` table, `directTopUpClearing` and `bankTransferClearing`, and `difference`, which is `bank + directTopUpClearing.balance - bankTransferClearing.balance - rechargeSuspense.balance - walletBalances - merchantPayables + merchantReceivables + merchantWriteOffExpense - feeRevenue + paidAheadOfBank + adjustments` and 0 when every wallet change went through the ledger. A clearing account answers `balance` in its own sign, debit for the direct top-ups and credit for the bank transfers, `items`, the count of its open items, and `oldestItemAgeSeconds`, the age of the oldest open item, or null when none is open. A balance in a clearing account is no difference, so it does not stop the payouts. Every comparison but `difference` and the bank claims is made for each currency by itself, while `bank`, `wallets`, `walletBalances` and the other balances above add every currency together, decision [0164](decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md), and a count never depends on how many rows are listed. `unbalancedEntries` counts the entries whose lines of one currency do not add up to 0, once for each such currency, `mismatchedWalletCount` counts the wallets whose balance differs from their account in the ledger in the currency of the wallet, or that have lines in another currency, and `mismatchedWallets` lists the first 50 of each currency by member id with `membershipId`, `currency`, `walletBalance` and `ledgerBalance`. `mismatchedReservedCount` counts the wallets whose `reserved` differs from what their open holds still set aside, in the same currency, and `mismatchedReserved` lists the first 50 of each currency by member id with `membershipId`, `currency`, `reserved` and `openHolds`. `mismatchedAccountBalanceCount` counts the accounts with a row in `account_balance`, the payables of a merchant, whose `booked` differs from the sum of their lines or whose `reserved` differs from what their open holds still set aside, each by account type, owner and currency, and the accounts of any other type but the wallet that have an open hold, which reserve nothing, and `mismatchedAccountBalances` lists the first 50 of each currency by account type and owner with `accountType`, `accountOwner`, `currency`, `booked`, `ledgerBalance`, `reserved` and `openHolds`. A row differs after a rollout from a release that does not write it, 0.17.0 and earlier. It reads every number in one read-only `REPEATABLE READ` transaction, so a wallet change that commits while it is read shows in all of them or in none. Each answer is a reconciliation run that money-service keeps, see [flow-states.md](flow-states.md#reconciliation-of-the-ledger): `runId` names it, `readAt` is when the statement that took the snapshot of its read began, never later than that snapshot, and `result` is `PASS`, `MISMATCH` or `NOT_APPLICABLE`. `MISMATCH` means the read has a finding that gates: `difference`, `unbalancedEntries` or `mismatchedWalletCount` is not 0, the lines of a currency do not add up to 0, an entry has no line, or a line names an account type money-service does not know. A caller that moves money checks `result` and, for an answer from an earlier release without it, the three numbers. `NOT_APPLICABLE` means that the ledger holds no line and nothing that gates was found. `findings` lists what the read found as its run keeps it, with the fields of a finding of [`GET /ledger/reconciliation/runs`](#get-ledgerreconciliationruns), and is empty when nothing was found. Requests that arrive while one instance reads share its read and its run, and a request never gets the answer of a read that ended before it arrived, though it may get one that began up to 8 seconds before, so a caller that needs a read after a moment compares `readAt` with it. A read that does not end within 8 seconds answers 503 `LEDGER_RECONCILIATION_TIMED_OUT`, a read that finds every connection of the reconciliation in use 503 `LEDGER_RECONCILIATION_BUSY`, and a read that fails otherwise 500. An answer that is not 200 carries no numbers, so a caller never takes the zeros of a read that did not end for a ledger that reconciles. `make smoke` checks that the bank and the clearing accounts hold the wallets, the payables and the fee revenue, that its direct top-up waits in the direct top-up clearing, and that no wallet differs.

`contract` is 2 from 0.21.0, [#686](https://github.com/chrysaor/jaypay-rs/issues/686), and says that the answer carries `freshness` and the scope of its run. `scope` says what a difference of the run stops, decision [0171](decisions/archive/0.21.0/0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md): `CLEAN` for `PASS` and `NOT_APPLICABLE`; `MERCHANT_ONLY` when every finding that gates is an `ACCOUNT_BALANCE_DIFFERS` of the payables of merchants and the run named each of them; and `GLOBAL` for every other `MISMATCH`, which includes any other finding that gates, a balance row of another account type or an owner that is not a merchant number, evidence whose counts do not add up, and more than 100 rows of merchants, where `merchantOverflow` is true. `merchantDifferenceCount` counts the rows of merchants that differ, by merchant and currency, and `merchantDifferences` lists them, at most 100, by currency and then merchant, with `merchantId`, `currency`, `booked`, `ledgerBalance`, `reserved` and `openHolds`, the same numbers as `mismatchedAccountBalances`. `merchantsDiffering` names each merchant of those rows once. A run of `algorithmVersion` 2, read by an earlier release, has none of these fields. The run keeps its scope and its rows of merchants in the transaction that completes it, and a check of the database refuses a completed run of algorithm 3 without a scope, and a scope that disagrees with its `result`.

`freshness` is `SHARED` for a request without the query parameter, which shares a read that is running as before, and `STRICT` for `?freshness=strict`, which waits for a read that starts after it arrived and shares only one that has not yet started, so its answer never comes from a snapshot taken before the request. A caller can send the header `x-jaypay-deadline-ms`, the milliseconds it waits for the answer, and money-service waits at most 15 seconds and that, less a second for the answer to travel. Reads asked for start at least 5 seconds apart, except for a request of a service named in `X-JayPay-Service` that sends neither `freshness` nor the header, as payment-service does, which shares the read that is running or starts one at once. Any request while 64 callers wait, a request that names no service in `X-JayPay-Service`, as a viewer's through the admin console does, while 32 such callers wait, so the services keep the other places, a request that would share a read that cannot end before its deadline, and a strict read whose spacing leaves no time for a read before its deadline answer 429 `RECONCILIATION_BUSY` with `Retry-After`, the whole seconds until it can be asked again, at least 1, at once instead of after waiting. A strict read that waits for a running read to end, and whose own read then does not start in time to end before its deadline, answers the same 429 when its deadline passes, and 503 `LEDGER_RECONCILIATION_TIMED_OUT` stays for a read that started in time and did not end. A query other than nothing or exactly `freshness=strict`, or a deadline that is not one whole number of at least 10000, the 8 seconds of a read, a second to start it and the second for the answer, answers 400 `INVALID_RECONCILIATION_REQUEST`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `freshness` | `one of strict` | no |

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
| `contract` | `int32` |
| `difference` | `int64` |
| `directTopUpClearing` | `object` |
| `directTopUpClearing.balance` | `int64` |
| `directTopUpClearing.items` | `int64` |
| `directTopUpClearing.oldestItemAgeSeconds` | `int64` |
| `feeRevenue` | `int64` |
| `findings` | `list of object` |
| `findings[].amount` | `int64` |
| `findings[].counted` | `int64` |
| `findings[].currency` | `string` |
| `findings[].gating` | `boolean` |
| `findings[].invariant` | `one of DIFFERENCE_NOT_ZERO, UNBALANCED_ENTRY, WALLET_DIFFERS, ACCOUNT_BALANCE_DIFFERS, RESERVED_DIFFERS, BANK_CLAIMS_DIFFER, JOURNAL_NOT_ZERO, EMPTY_ENTRY, UNKNOWN_ACCOUNT_TYPE` |
| `findings[].sample` | `list of string` |
| `freshness` | `one of SHARED, STRICT` |
| `merchantDifferenceCount` | `int64` |
| `merchantDifferences` | `list of object` |
| `merchantDifferences[].booked` | `int64` |
| `merchantDifferences[].currency` | `string` |
| `merchantDifferences[].ledgerBalance` | `int64` |
| `merchantDifferences[].merchantId` | `string` |
| `merchantDifferences[].openHolds` | `int64` |
| `merchantDifferences[].reserved` | `int64` |
| `merchantOverflow` | `boolean` |
| `merchantPayables` | `int64` |
| `merchantReceivables` | `int64` |
| `merchantWriteOffExpense` | `int64` |
| `merchantsDiffering` | `list of string` |
| `mismatchedAccountBalanceCount` | `int64` |
| `mismatchedAccountBalances` | `list of object` |
| `mismatchedAccountBalances[].accountOwner` | `string` |
| `mismatchedAccountBalances[].accountType` | `string` |
| `mismatchedAccountBalances[].booked` | `int64` |
| `mismatchedAccountBalances[].currency` | `string` |
| `mismatchedAccountBalances[].ledgerBalance` | `int64` |
| `mismatchedAccountBalances[].openHolds` | `int64` |
| `mismatchedAccountBalances[].reserved` | `int64` |
| `mismatchedReserved` | `list of object` |
| `mismatchedReserved[].currency` | `string` |
| `mismatchedReserved[].membershipId` | `string` |
| `mismatchedReserved[].openHolds` | `int64` |
| `mismatchedReserved[].reserved` | `int64` |
| `mismatchedReservedCount` | `int64` |
| `mismatchedWalletCount` | `int64` |
| `mismatchedWallets` | `list of object` |
| `mismatchedWallets[].currency` | `string` |
| `mismatchedWallets[].ledgerBalance` | `int64` |
| `mismatchedWallets[].membershipId` | `string` |
| `mismatchedWallets[].walletBalance` | `int64` |
| `paidAheadOfBank` | `int64` |
| `rechargeSuspense` | `object` |
| `rechargeSuspense.balance` | `int64` |
| `rechargeSuspense.items` | `int64` |
| `rechargeSuspense.oldestItemAgeSeconds` | `int64` |
| `unbalancedEntries` | `int64` |
| `readAt` | `instant` |
| `result` | `one of PASS, MISMATCH, NOT_APPLICABLE` |
| `runId` | `int64` |
| `scope` | `one of CLEAN, MERCHANT_ONLY, GLOBAL` |
| `unbalancedEntries` | `int64` |
| `walletBalances` | `int64` |
| `wallets` | `int64` |

### GET `/ledger/reconciliation/runs`

`GET /ledger/reconciliation/runs` lists the reconciliation runs of the ledger, newest first, scheduled and asked for, with the findings of each, and `GET /ledger/reconciliation/runs/{runId}` one of them, or 404 `RECONCILIATION_RUN_NOT_FOUND`. A run is `RUNNING`, `COMPLETED`, `FAILED`, `TIMED_OUT` or `ABANDONED`, and its `result` is `PASS`, `MISMATCH` or `NOT_APPLICABLE` when it completed, `INCOMPLETE` when it ended otherwise, and null while it runs. `slot` is the minute a scheduled run was claimed for, null for a run that was asked for. `snapshotXmin` is the oldest transaction id the read could not see, `failure` why a run did not complete. A finding names an invariant the read found broken in one currency, with `gating` true when it decides `MISMATCH`, `counted`, `amount` for a sum of money, and `sample`, up to 50 entry keys, member ids, accounts or account types, decision [0164](decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md). `JOURNAL_NOT_ZERO` is a currency whose lines do not add up to 0, with their sum in `amount`. `UNBALANCED_ENTRY` counts the entries whose lines of the currency do not add up to 0, `EMPTY_ENTRY` the entries without a line, and `UNKNOWN_ACCOUNT_TYPE` the lines of the currency on an account type money-service does not know, with the types in `sample`. `WALLET_DIFFERS`, `RESERVED_DIFFERS` and `ACCOUNT_BALANCE_DIFFERS` count for the currency what `mismatchedWalletCount`, `mismatchedReservedCount` and `mismatchedAccountBalanceCount` of `GET /ledger/reconciliation` count. `DIFFERENCE_NOT_ZERO`, the cross-check `difference` of the journal with the `wallet` table, and `BANK_CLAIMS_DIFFER` are sums over every currency, and `currency` is null for them and for `EMPTY_ENTRY`. Every invariant gates but `RESERVED_DIFFERS` and `BANK_CLAIMS_DIFFER`. `algorithmVersion` is 3 for a run that names its scope, as [`GET /ledger/reconciliation`](#get-ledgerreconciliation) says, 2 for a run that checks each currency without a scope, and a run with 1 was read before and has no currency in its findings.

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
| `runs[].algorithmVersion` | `int32` |
| `runs[].deadlineAt` | `instant` |
| `runs[].endedAt` | `instant` |
| `runs[].entriesCounted` | `int64` |
| `runs[].failure` | `string` |
| `runs[].findings[].amount` | `int64` |
| `runs[].findings[].counted` | `int64` |
| `runs[].findings[].currency` | `string` |
| `runs[].findings[].gating` | `boolean` |
| `runs[].findings[].invariant` | `one of DIFFERENCE_NOT_ZERO, UNBALANCED_ENTRY, WALLET_DIFFERS, ACCOUNT_BALANCE_DIFFERS, RESERVED_DIFFERS, BANK_CLAIMS_DIFFER, JOURNAL_NOT_ZERO, EMPTY_ENTRY, UNKNOWN_ACCOUNT_TYPE` |
| `runs[].findings[].sample` | `list of string` |
| `runs[].instance` | `string` |
| `runs[].linesCounted` | `int64` |
| `runs[].merchantDifferenceCount` | `int64` |
| `runs[].merchantDifferences` | `list of object` |
| `runs[].merchantDifferences[].booked` | `int64` |
| `runs[].merchantDifferences[].currency` | `string` |
| `runs[].merchantDifferences[].ledgerBalance` | `int64` |
| `runs[].merchantDifferences[].merchantId` | `string` |
| `runs[].merchantDifferences[].openHolds` | `int64` |
| `runs[].merchantDifferences[].reserved` | `int64` |
| `runs[].merchantOverflow` | `boolean` |
| `runs[].merchantsDiffering` | `list of string` |
| `runs[].outcome` | `one of RUNNING, COMPLETED, FAILED, TIMED_OUT, ABANDONED` |
| `runs[].readAt` | `instant` |
| `runs[].reason` | `one of SCHEDULED, ON_DEMAND` |
| `runs[].result` | `one of PASS, MISMATCH, INCOMPLETE, NOT_APPLICABLE` |
| `runs[].runId` | `int64` |
| `runs[].scope` | `one of CLEAN, MERCHANT_ONLY, GLOBAL` |
| `runs[].slot` | `instant` |
| `runs[].snapshotXmin` | `int64` |
| `runs[].startedAt` | `instant` |

### GET `/ledger/new-remittance-entries`

`GET /ledger/new-remittance-entries` walks the entries the journal got since a place, in the order of the transactions that posted them, and answers those that name a remittance, each with the id of that remittance, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The [check of the remittances of remittance-service against the ledger](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger) calls it and learns from it which remittances to look at. The gateway does not route it, and only remittance-service may ask: any other caller gets 403 `REMITTANCES_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It changes no row, so it is safe to ask again, but it is no pure read: each page commits one small message to the write-ahead log of the database, as a page of [`GET /ledger/payment-entries`](#get-ledgerpayment-entries) does, and a server that only reads, such as a standby, cannot answer it.

An entry names a remittance by the first of these rules that gives an id, and `remittanceId` is the `<id>` of that rule:

1. Its key is `confirmed:remittance-<id>-decrease`, `not-paid:remittance-<id>-decrease` or `recovered:remittance-<id>-decrease`.
2. Its key is `remittance-<id>-decrease`, `remittance-<id>-increase` or `remittance-<id>-refund`.
3. One of its lines is on `BANK_TRANSFER_CLEARING` or `PAID_AHEAD_OF_BANK` and the owner of that account is `remittance-<id>-decrease`. When two such lines name different remittances, the smaller id is answered.
4. The wallet change under its key refunds the request `remittance-<id>-decrease`.

The id is whatever text stands there, at least one character, and need not be a UUID: `remittance-7-decrease` names the remittance `7`, and `remittance-a-increase-decrease` names `a-increase`. A key such as `remittance--decrease`, `remittance-7-transfer` or `confirmed:remittance-7-increase` names none. The ledger does not look whether remittance-service has such a remittance, and it does not look at the lines of an entry that its key already names. An entry of a payout is not answered: its accounts belong to `payout:<paymentId>` or to the request of a second transfer, and not to a request of a remittance. An entry of an adjustment is answered when rule 3 names a remittance for it.

The answer carries no line: the lines of the entries of a remittance are those of [`POST /ledger/remittance-entries-by-id`](#post-ledgerremittance-entries-by-id). The two are read in different transactions, so an entry posted between them is in one and not in the other.

The places `after`, `until` and `next`, the bound that a transaction left open holds back, `size`, 400 `INVALID_PAGE`, 409 `LEDGER_WENT_BACK`, `incarnation` and the rule a caller follows after either are those of [`GET /ledger/payment-entries`](#get-ledgerpayment-entries), and so are `watermark`, `read`, `counted` and `entriesWithoutATransactionId`. `countedOfRemittances` is how many of the counted entries name a remittance, which is how many `entries` must hold. `entries[].postingXid` is the transaction that posted the entry.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |
| `until` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `after` | `string` |
| `counted` | `int64` |
| `countedOfRemittances` | `int64` |
| `entries` | `list of object` |
| `entries[].key` | `string` |
| `entries[].postingXid` | `string` |
| `entries[].remittanceId` | `string` |
| `entriesWithoutATransactionId` | `boolean` |
| `incarnation` | `string` |
| `next` | `string` |
| `read` | `int32` |
| `until` | `string` |
| `watermark` | `string` |

### GET `/ledger/remittance-entries`

`GET /ledger/remittance-entries` walks the whole journal in the order of its entry keys and answers the entries that name a remittance, each with the id of that remittance, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The lap of the [check of the remittances of remittance-service against the ledger](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger) calls it after it read the old remittances, to find an old entry whose remittance remittance-service does not have. The gateway does not route it, and only remittance-service may ask: any other caller gets 403 `REMITTANCES_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It reads one snapshot and changes nothing.

An entry names a remittance by the rules of [`GET /ledger/new-remittance-entries`](#get-ledgernew-remittance-entries), and the answer carries no line either. It reads the entries of every flow and leaves out those that name no remittance, because an entry can name a remittance by a line or by the wallet change under its key and not by its key.

`size`, `after`, `until`, `next`, 400 `INVALID_PAGE`, `watermark`, `read` and `counted` are those of [`GET /ledger/top-up-entries`](#get-ledgertop-up-entries): a page reads up to `size` entries of the journal, so it can hold fewer entries, none included, while `next` is not null, and a walk that sends the `until` of its first page with every later one ends while entries are still posted. `countedOfRemittances` is how many of the counted entries name a remittance, which is how many `entries` must hold. It does not answer 409 `LEDGER_WENT_BACK` and tells no `incarnation`: the walk of the new entries notices a ledger that went back.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |
| `until` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `after` | `string` |
| `counted` | `int64` |
| `countedOfRemittances` | `int64` |
| `entries` | `list of object` |
| `entries[].key` | `string` |
| `entries[].remittanceId` | `string` |
| `next` | `string` |
| `read` | `int32` |
| `until` | `string` |
| `watermark` | `string` |

### GET `/ledger/request-ids/{requestId}`

`GET /ledger/request-ids/{requestId}` says what the ledger used a request id for, from the records it keeps, so that wallet-service can tell a top-up it opened from one money-service started and from another change. It answers 200 for every well-formed id, `NONE` included, and never 404, and a `requestId` that is not well formed answers 400 `INVALID_REQUEST_ID`. The gateway does not route it, only wallet-service may ask, and any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It reads one snapshot and changes nothing: it is a question, not a claim of the id, and the steps under `/ledger/top-ups/{requestId}` still refuse an id another flow keeps with 409 `TOP_UP_OPENED_ELSEWHERE`. wallet-service asks it before it starts a top-up under a `requestId` it does not know: `NONE` and `WALLET_TOP_UP` start the top-up, `OTHER_CHANGE` and `LEGACY_TOP_UP` are answered 409 `REQUEST_ID_REUSED`, and `UNKNOWN`, `CONTRADICTORY` or no answer 503 `OLD_TOP_UP_NOT_CONFIRMED`. wallet-service also asks it for a top-up the ledger refused after the bank was charged: `LEGACY_TOP_UP` with a status other than `VOIDED` is a top-up money-service started, with its `amount` and `status`, `NONE` and `OTHER_CHANGE` are none, and any other answer is no answer.

`use` is decided in this order:

0. A command in a scope this release does not know, such as one a later release wrote before a rollback: `UNKNOWN` with `SCOPE_UNKNOWN`, and the id is listed.
1. No change of a wallet, no command, no `ledger_top_up_opened` row, no saga of money-service, no line of an entry under the id and no line of `RECHARGE_SUSPENSE` of the id: `NONE`. An id without a change whose journal names a top-up from the bank, an entry under the id with a line on `BANK` and one on a wallet, or a line of `RECHARGE_SUSPENSE` of the id, is `UNKNOWN` with `CHANGE_MISSING`, whatever commands of other scopes name it, and it is listed. Any other id without a change that commands of other scopes, such as `HOLD` or `PAYOUT`, or lines of the journal name is `OTHER_CHANGE`, and it is not listed.
2. A row of `ledger_top_up_opened`, a command `TOP_UP` in the scope `CHANGE`, or a saga of money-service claims the id as a top-up. Each record is then checked against the change of the wallet and the journal: the change is an increase that refunds nothing, the command is `TOP_UP` with the fingerprint of the request id, the member and the amount of the change, its result is the status of the change, and the entry under the request id credits that amount to the wallet of that member from `BANK` only when the change `SUCCEEDED`, while each line of `RECHARGE_SUSPENSE` of the id in its own entries `held:<id>`, `released:<id>`, `<id>-held` and `<id>-released` holds that amount. A line of that account in another entry, such as an adjustment, is not compared. A change that `SUCCEEDED` without that entry is `UNKNOWN` with `JOURNAL_MISSING`, whichever of the three records claims it. With all of them in agreement, the id is `WALLET_TOP_UP` when `ledger_top_up_opened` has it, with `openedBy`, `LEGACY_TOP_UP` with `registeredIn` `LEDGER_COMMAND` when the command has it, and `LEGACY_TOP_UP` with `registeredIn` `SAGA` when only the saga does. The `caller` of the command is not read: a step of wallet-service records `TOP_UP` with the caller `money-service`, the name of the business flow, as the saga does. A recharge that fails at once because the member has no registered bank account records `TOP_UP` with the result `FAILED` and no entry, so it is `LEGACY_TOP_UP` with `registeredIn` `LEDGER_COMMAND` too.
3. A change of the wallet with another command in the scope `CHANGE`, such as `CREDIT`, `DEBIT_TO_BANK` or `REVERSAL`: `OTHER_CHANGE`.
4. A change of the wallet without any command, as each change before migration `0027` is: an increase that refunds nothing, is not `VOIDED`, is not the credit of a remittance and whose entry does not take the money from `DIRECT_TOP_UP_CLEARING` is `LEGACY_TOP_UP` with `registeredIn` `WALLET_CHANGE_ONLY` when its journal agrees as in 2 and shows a top-up, an entry under the id that credits the wallet from `BANK` or a line of `RECHARGE_SUSPENSE` in its own entries. A change that `SUCCEEDED` and shows only such lines of `RECHARGE_SUSPENSE` is `UNKNOWN` with `JOURNAL_MISSING`. Without such a journal nothing tells a top-up from a direct credit of that time, and the change is `UNKNOWN` with `KIND_NOT_PROVABLE`. Any other such change is `OTHER_CHANGE`.
5. A record that disagrees with another is `CONTRADICTORY`, and a record that is needed and missing, or a status, a type of change, an operation or a version of a fingerprint the service does not know, is `UNKNOWN`. Neither is `NONE` nor a top-up of either service, and `problems` names each reason, the disagreements first.

A record of another scope does not change the answer, so `commands` can list `REVERSAL` next to `TOP_UP`. `OTHER_CHANGE` answers `operation` and `changeType` without the member, the amount and the status. `amount` is in KRW, the one currency of the ledger. `inReview` is true while the change is `ROLLBACK_UNCONFIRMED` or `CHARGE_REFUSED_BUT_MOVED` and a review holds it, and `running` while the saga of money-service for it has not ended.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `changeType` | `one of INCREASE, DECREASE` |
| `commands` | `list of object` |
| `commands[].operation` | `string` |
| `commands[].scope` | `string` |
| `inReview` | `boolean` |
| `membershipId` | `string` |
| `openedBy` | `string` |
| `operation` | `string` |
| `problems` | `list of one of OPENED_AND_RUN_BY_THE_SAGA, NOT_AN_INCREASE, COMMAND_OF_ANOTHER_OPERATION, COMMAND_CONTENT_DIFFERS, RESULT_DIFFERS, JOURNAL_DIFFERS, CHANGE_MISSING, CHANGE_TYPE_UNKNOWN, STATUS_UNKNOWN, OPERATION_UNKNOWN, SCOPE_UNKNOWN, FINGERPRINT_VERSION_UNKNOWN, COMMAND_MISSING, JOURNAL_MISSING, KIND_NOT_PROVABLE` |
| `registeredIn` | `one of LEDGER_COMMAND, SAGA, WALLET_CHANGE_ONLY` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `running` | `boolean` |
| `status` | `string` |
| `use` | `one of NONE, WALLET_TOP_UP, LEGACY_TOP_UP, OTHER_CHANGE, UNKNOWN, CONTRADICTORY` |

### GET `/ledger/new-top-up-entries`

`GET /ledger/new-top-up-entries` walks the entries the journal got since a place, in the order of the transactions that posted them, and answers those that are of a top-up, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The [pass of wallet-service over its top-ups and the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) walks with it from the place it keeps, 1,000 entries a page. The gateway does not route it, and only wallet-service may ask: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It changes no row, so it is safe to ask again, but it is no pure read: each page commits one small message to the write-ahead log of the database, as a page of [`GET /ledger/payment-entries`](#get-ledgerpayment-entries) does, and a server that only reads, such as a standby, cannot answer it.

Which entry is of a top-up, which is of another flow and what its `requestId` is follow the rule of [`GET /ledger/top-up-entries`](#get-ledgertop-up-entries), and both walks build it from the same text of SQL. Over one journal the two tell the same entries, apart from an entry from before 0.21.0, which carries no transaction id and is in no page of this walk.

The places `after`, `until` and `next`, the bound that a transaction left open holds back, `size`, 400 `INVALID_PAGE`, 409 `LEDGER_WENT_BACK`, `incarnation` and the rule a caller follows after either are those of [`GET /ledger/payment-entries`](#get-ledgerpayment-entries), and so are `watermark`, `read`, `counted` and `entriesWithoutATransactionId`. `countedOfTopUps` is how many of the counted entries are of a top-up and not of another flow, which is how many `entries` must hold. `entries[].postingXid` is the transaction that posted the entry. `lines` holds every line of an entry.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |
| `until` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `after` | `string` |
| `counted` | `int64` |
| `countedOfTopUps` | `int64` |
| `entries` | `list of object` |
| `entries[].entryKey` | `string` |
| `entries[].lines` | `list of object` |
| `entries[].lines[].accountOwner` | `string` |
| `entries[].lines[].accountType` | `string` |
| `entries[].lines[].amount` | `int64` |
| `entries[].lines[].currency` | `string` |
| `entries[].postingXid` | `string` |
| `entries[].recordedAt` | `instant` |
| `entries[].requestId` | `string` |
| `entriesWithoutATransactionId` | `boolean` |
| `incarnation` | `string` |
| `next` | `string` |
| `ofAnotherFlow` | `int32` |
| `read` | `int32` |
| `until` | `string` |
| `watermark` | `string` |

### GET `/ledger/top-up-entries`

`GET /ledger/top-up-entries` walks the journal in the order of its entry keys and answers the entries that are of a top-up by their accounts, from `BANK` to a wallet or through the `RECHARGE_SUSPENSE` account of a top-up, so that wallet-service can find one it knows nothing of. `requestId` is the owner of that suspense account, or the entry key when there is none. An entry of a wallet increase wallet-service did not open, of an adjustment linked to its command or of the opening balance of a wallet is of another flow: it is left out and counted in `ofAnotherFlow`. The gateway does not route it, and only wallet-service may ask: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. It reads and changes nothing. wallet-service 0.22.0 walks the whole journal with it in every [pass over its top-ups and the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger). The pass of wallet-service 0.23.0 walks [`GET /ledger/new-top-up-entries`](#get-ledgernew-top-up-entries) for the new entries, and calls this one only at its end, a page of 1,000 at a time, in the [lap over the old top-ups and the old entries](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)).

It pages forward: `size`, 1 to 1000 and 500 when it is not sent, is how many entries of the journal a page reads, so a page can hold fewer entries, none included, while `next` is not null, and `after` is the `next` of the page before. `next` is an opaque mark of the last key read, its UTF-8 bytes in lowercase hexadecimal, and is null on the last page. Another `size`, an `after` that is not such a mark, an empty one included, `requestId`, `membershipId` or a parameter sent twice answers 400 `INVALID_PAGE`. Each page reads the journal as it is then, so an entry posted behind the walk is found by the next walk.

`until` is the cursor of the last entry the walk reads. Without it the ledger takes the last entry of the journal as it is then. Every page answers the `until` it used, so a walk that sends the `until` of its first page with every later one ends while entries are still posted. `until` takes the cursors `after` takes. One that comes before `after` answers 400 `INVALID_PAGE`, so that it is not read as the end of a walk, and one equal to `after` answers an empty page.

A page also tells what a caller needs to see that nothing was left out. It is read in one transaction that sees one state of the ledger, and `watermark` is the oldest transaction that was still running then.

- `after` is the cursor the caller sent, `null` when it sent none, and `until` is `null` only when the journal is empty and the caller sent none.
- `read` is how many entries of the journal the page read, before it left any out.
- `counted` is how many entries the journal has after `after` up to `next`, or up to `until` when `next` is `null`. The ledger counts them apart from the page, up to the `next` it answers and not up to the last entry it read, so a `next` that skips or goes back makes `counted` differ from `read`.
- `countedOfTopUps` is how many of the counted ones are of a top-up and not of another flow, which is how many `entries` must hold.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |
| `until` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `after` | `string` |
| `counted` | `int64` |
| `countedOfTopUps` | `int64` |
| `entries` | `list of object` |
| `entries[].entryKey` | `string` |
| `entries[].lines` | `list of object` |
| `entries[].lines[].accountOwner` | `string` |
| `entries[].lines[].accountType` | `string` |
| `entries[].lines[].amount` | `int64` |
| `entries[].lines[].currency` | `string` |
| `entries[].recordedAt` | `instant` |
| `entries[].requestId` | `string` |
| `next` | `string` |
| `ofAnotherFlow` | `int32` |
| `read` | `int32` |
| `until` | `string` |
| `watermark` | `string` |

### GET `/ledger/top-ups`

`GET /ledger/top-ups` lists the top-ups the steps of the caller opened on the ledger, in the order of their `requestId`, each with what the ledger credited to the wallet for it, `credited`, and what it still holds of it in `RECHARGE_SUSPENSE`, `held`. The gateway does not route it, and only wallet-service may ask: nothing calls it in this release. It pages forward: `size`, 1 to 1000 and 500 when it is not sent, and `after`, the `next` of the page before, which is the last `requestId` of that page. `next` is null on the last page. `requestId` answers that one top-up or none, and is sent without `after`. Another parameter, such as `membershipId`, answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `requestId` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `next` | `string` |
| `topUps` | `list of object` |
| `topUps[].amount` | `int64` |
| `topUps[].credited` | `int64` |
| `topUps[].held` | `int64` |
| `topUps[].membershipId` | `string` |
| `topUps[].requestId` | `string` |
| `topUps[].status` | `one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED` |

### GET `/ledger/top-ups/{requestId}`

`GET /ledger/top-ups/{requestId}` answers a top-up as the ledger keeps it, so that wallet-service learns the result of a step without sending it again, and 404 `TOP_UP_NOT_FOUND` when the ledger has none with that `requestId`. The gateway does not route it, and only wallet-service may ask. It answers only a top-up that the steps of the caller opened, and 404 `TOP_UP_NOT_FOUND` for any other `requestId`, and a `requestId` that is not well formed answers 400 `INVALID_REQUEST_ID`.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestId` | string | yes |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `status` | one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED | yes |

### GET `/money/jobs`

`GET /money/jobs` lists the scheduled jobs of money-service, which is one: `post-the-payments-of-batches`, [the work on the payments of a batch](flow-states.md#the-work-on-the-payments-of-a-batch). Its `periodSeconds` is 60 and its `offsetSeconds` 0. The timer starts a run only when there is work, so a job without a run is `IDLE` and not `OVERDUE`. The answer has the fields of [`GET /wallet/jobs`](#get-walletjobs). `openRun` is the row of `scheduled_job_run` without an end, and `openRun.movedAt` the time of its last part. The gateway has no route to the job yet.

Request body: none

### GET `/money/jobs/{name}`

`GET /money/jobs/{name}` answers one scheduled job with what it does at `readAt`, with the fields, the states and the errors of [`GET /wallet/jobs/{name}`](#get-walletjobsname).

Request body: none

### GET `/money/jobs/{name}/changes`

`GET /money/jobs/{name}/changes` lists what staff did to the job, newest first, as [`GET /wallet/jobs/{name}/changes`](#get-walletjobsnamechanges) does, with the same pages and errors.

Request body: none

### GET `/money/approvals`

`GET /money/approvals` and `POST /money/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` list and decide the requests of money-service, see [Approval of an action on money](services.md#approval-of-an-action-on-money).

It pages newest first: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, the `approvalId` of the last row. It answers `approvals` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `approvals` | `list of object` |
| `approvals[].action` | `string` |
| `approvals[].amount` | `int64` |
| `approvals[].approvalId` | `int64` |
| `approvals[].decisions` | `list of object` |
| `approvals[].decisions[].decidedAt` | `instant` |
| `approvals[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `approvals[].decisions[].reason` | `string` |
| `approvals[].decisions[].reasonCode` | `string` |
| `approvals[].decisions[].reference` | `string` |
| `approvals[].decisions[].staff` | `string` |
| `approvals[].detail` | `object` |
| `approvals[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `approvals[].outcome` | `string` |
| `approvals[].reason` | `string` |
| `approvals[].reasonCode` | `string` |
| `approvals[].reference` | `string` |
| `approvals[].requestedAt` | `instant` |
| `approvals[].requestedBy` | `string` |
| `approvals[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `approvals[].subject` | `string` |
| `approvals[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |
| `nextBefore` | `int64` |

### POST `/ledger/adjustment-requests`

`POST /ledger/adjustment-requests` asks for an adjustment entry of a staff member under a `requestId`, with `incident`, 2 to 20 `lines` of `accountType`, `accountOwner` and `amount` that add up to 0, and the reason and the reference of the evidence. Its amount is the sum of the debits, and it waits for approval as below. An adjustment that would leave a merchant owed less than its open holds set aside answers 409 `MERCHANT_MONEY_HELD` and records nothing, and an approved one stays approved and is carried out once the hold ended. The `requestId` is a UUID that the caller makes once for the adjustment and sends again with every copy of it. A missing, `null` or malformed `requestId` answers 400 `INVALID_ADJUSTMENT` and writes nothing. A request is decided once, in one transaction: recorded alone, 201 with the adjustment, or waiting for approval, 202 with the approval, whose `detail.requestId` names the request. A refusal, such as 409 `MERCHANT_MONEY_HELD`, writes nothing, and the same `requestId` may be sent again.

New general adjustments refuse lines for `MERCHANT_RECEIVABLES` or `MERCHANT_WRITE_OFF_EXPENSE`. The same restriction applies to saved approvals that have yet to post. An exact retry of a previously committed adjustment returns its recorded result.

The admin console makes the `requestId` when the form of an adjustment opens and keeps it until the operator starts a new one. Once a body is sent, the form is locked to it until an answer says what happened. When an answer was lost, every later answer that does not say what the ledger keeps, such as a 404 of an instance of the release before, leaves the outcome unknown, and the console offers only Send again, which sends the same body under the same `requestId`. It shows the refusal of a copy, and the operator may start a new adjustment after looking under Approvals and in the ledger. A 404, or a refusal with an error code, to a first send records nothing and unlocks the form. After `ADJUSTMENT_REQUEST_ENDED`, `REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT` or `ADJUSTMENT_REQUEST_INCONSISTENT` it does not send that `requestId` again.

A copy of a request that was decided writes nothing and answers what the ledger keeps of it:

| What the ledger keeps | Answer |
| --- | --- |
| An adjustment recorded alone | 201 with that adjustment |
| An approval that waits or is approved and not carried out | 202 with the approval as it is now |
| An approval carried out, by this release or the one before | 201 with that adjustment |
| An approval refused, cancelled, expired or overtaken | 409 `ADJUSTMENT_REQUEST_ENDED` |
| Another body or another staff member under the same `requestId` | 409 `REQUEST_ID_USED_FOR_ANOTHER_ADJUSTMENT` |
| A request, approval and adjustment that do not agree | 503 `ADJUSTMENT_REQUEST_INCONSISTENT`, nothing posted |

The body is compared by the staff member, the reason code, the reason, the reference, the incident and the lines in their order, with the spaces around an `accountOwner` left out. Decision [0179](decisions/archive/0.21.0/0179-an-adjustment-request-is-one-row-decided-once-and-its-state-is-read-from-the-ledger.md).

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
| `requestId` | `string` |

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
| `requestId` | `string` |

### POST `/ledger/account-balances/recount`

`POST /ledger/account-balances/recount` sets the balance row of one account to the sum of its lines, and what the row reserves to what the open holds on the account still set aside, with `accountType`, `accountOwner`, `reasonCode` and `reason`, and the staff member from `X-JayPay-Staff`. `currency` is three capital letters and `KRW` when it is not sent. Only an account with a balance row is counted again, which is `MERCHANT_PAYABLES`, and anything else answers 400 `INVALID_ACCOUNT_TO_RECOUNT`. It takes the row before it reads the lines, so it waits for an entry that is being written and counts its lines. No ledger entry is written and no money moves. A row of `account_balance_recount` keeps the amount before, `null` when the account had no row, the amount after, what the row reserved before and after, the staff member, the reason and the reference. A row that is equal to its lines and reserves what its open holds set aside answers 409 `ACCOUNT_BALANCE_NOT_DIFFERENT` and writes nothing. Decision [0129](decisions/archive/0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md).

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | no |
| `reasonCode` | string | yes |
| `reason` | string | yes |
| `reference` | string | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `recountId` | integer | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `bookedBefore` | integer or null | yes |
| `bookedAfter` | integer | yes |
| `reservedBefore` | integer | yes |
| `reservedAfter` | integer | yes |

### POST `/ledger/bank-claims/answer`

`POST /ledger/bank-claims/answer` reads `requestId`, the request id of the debit of a remittance refunded ahead of the bank, and `bankPaid`, and settles its claim once. Only remittance-service calls it.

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

### POST `/ledger/bank-claims/paid-twice`

`POST /ledger/bank-claims/paid-twice` books the second transfer of a payout the bank paid twice as a claim on its merchant, once: `requestId` is the request id of the payout a person closed as not paid, and `paymentId`, `merchantId` and `amount` are those of the payout the ledger confirmed. It answers 409 `PAYOUT_NOT_CONFIRMED`, `NOT_THE_AMOUNT_OF_THE_PAYOUT` or `NOT_THE_MERCHANT_OF_THE_PAYOUT` otherwise, and 409 `REQUEST_ID_REUSED` when the claim of that `requestId` was booked for another payment, merchant or amount. Only payment-service calls it.

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `merchantId` | `string` |
| `paymentId` | `string` |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |
| `status` | `one of RECOVERABLE, RECOVERED` |

### POST `/ledger/bank-claims/recover`

`POST /ledger/bank-claims/recover` marks a `RECOVERABLE` claim as `RECOVERED`, once, with an entry that moves its amount from `PAID_AHEAD_OF_BANK` to `BANK`, and keeps the staff member, the reason and the evidence in `reference`, which it requires. It answers 409 `NO_BANK_CLAIM` without a claim and `BANK_CLAIM_NOT_RECOVERABLE` for a claim the bank did not pay. payment-service and remittance-service call it.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `requestId` | `string` |
| `staff` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |
| `status` | `RECOVERED` |

### POST `/ledger/bank-balance/checkpoints/candidates/{candidateId}/approval`

`POST /ledger/bank-balance/checkpoints/candidates/{candidateId}/approval` makes a confirmed candidate of the quarantined checkpoint of the bank balance the head, as a new root, and leaves the quarantine. The head then owes a verification, which the next look of `verify-bank-balance-sums` runs whatever the age of the last one, and the days completed since the boundary of the candidate are recounted. It is one of the five steps of a person on the checkpoint, decision [0187](decisions/archive/0.21.0/0187-a-person-takes-each-step-on-the-checkpoint-of-the-bank-balance-once-under-its-lock-and-the-revision-they-read.md). Each step is taken only through the admin console, by the staff member in `X-JayPay-Staff`, whose role of the admin console in `X-JayPay-Staff-Roles` grants it: an approval needs `operator` or `admin`, and the other four need `admin`, decision [0189](decisions/archive/0.21.0/0189-the-steps-on-the-checkpoint-of-the-bank-balance-are-granted-by-the-roles-of-the-admin-console.md). A step answers 403 `STAFF_NOT_NAMED` to a call without a staff member and 403 `CHECKPOINT_STEP_NOT_GRANTED` to a role that does not grant it, or to a call from a service or the customer site. Each step sends a `requestId`, a UUID, the `revision` of the state that `GET /ledger/bank-balance/checkpoint` answered and a `reason` of 1 to 1000 characters, and is written under the lock of the comparison in one transaction with its answer. The same `requestId` sent again by the same person with the same body answers the answer kept, and with another person, step, target or body answers 409 `REQUEST_ID_REUSED`. A step answers 409 `STATE_MOVED` when the state moved past the `revision`, 503 `CHECKPOINT_BUSY` when a comparison held the lock longer than the step waits or the integrity findings could not be read, and 409 `CHECKPOINT_SUPERSEDED` once the payout control was activated, and writes nothing then. An approval answers 404 `CANDIDATE_NOT_FOUND`, 409 `CANDIDATE_NOT_CONFIRMED` for a candidate that two equal reads did not confirm or whose repair ended, 409 `CANDIDATE_NOT_OF_THE_HEAD` for one read for another head, generation or quarantine, 409 `CHECKPOINT_NOT_REPAIRABLE` while the history is stopped or an incident is open, and 409 `GENERATION_CHANGED` when the writer of the ledger is not the generation of the candidate. `recountWorkId` is null when no completed day follows the boundary.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `requestId` | `string` |
| `revision` | `int64` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of APPROVE_CANDIDATE, RECORD_FINDING_EVENTS, DISPOSE_READS, RESTART_HISTORY, END_OBLIGATION` |
| `candidateId` | `int64` |
| `eligibility` | `string` |
| `recountWorkId` | `int64, null` |
| `replacedCheckpointId` | `int64` |
| `replacementId` | `int64` |
| `requestId` | `string` |
| `revision` | `int64` |
| `rootCheckpointId` | `int64` |
| `target` | `string` |

### POST `/ledger/bank-balance/checkpoints/repairs/{repairId}/disposition`

`POST /ledger/bank-balance/checkpoints/repairs/{repairId}/disposition` records what a person found when two complete reads of the candidate differ, in `disposition`, 1 to 1000 characters, and ends the incident. Neither read is used: the next look of `repair-bank-balance-checkpoint` starts a repair from the root, with `scopeReason` `READS_DISPOSED`, and reads twice again. It needs `admin` and follows the rules of the approval above. It answers 400 `DISPOSITION_REQUIRED` without a disposition, 404 `REPAIR_NOT_FOUND`, and 409 `READS_DO_NOT_DIFFER` for a repair that is not open with two reads that differ.

Request body: `object`

| Field | Type |
| --- | --- |
| `disposition` | `string` |
| `reason` | `string` |
| `requestId` | `string` |
| `revision` | `int64` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of APPROVE_CANDIDATE, RECORD_FINDING_EVENTS, DISPOSE_READS, RESTART_HISTORY, END_OBLIGATION` |
| `eligibility` | `string` |
| `repairId` | `int64` |
| `requestId` | `string` |
| `revision` | `int64` |
| `target` | `string` |

### POST `/ledger/bank-balance/checkpoints/restart`

`POST /ledger/bank-balance/checkpoints/restart` restarts a stopped history of the checkpoint: it retires the generation of the database the history was built on, writes an obligation `ABANDONED_HISTORY` for its chain, and empties the head, so the next comparison builds a new root. It needs `admin` and follows the rules of the approval above. It answers 409 `HISTORY_NOT_STOPPED` while the history is not stopped. `retiredGenerationId` and `obligationId` are null when the stopped history had no generation.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `requestId` | `string` |
| `revision` | `int64` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of APPROVE_CANDIDATE, RECORD_FINDING_EVENTS, DISPOSE_READS, RESTART_HISTORY, END_OBLIGATION` |
| `eligibility` | `string` |
| `obligationId` | `int64, null` |
| `requestId` | `string` |
| `restartId` | `int64` |
| `retiredGenerationId` | `int64, null` |
| `revision` | `int64` |
| `target` | `string` |

### POST `/ledger/bank-balance/coverage-obligations/{obligationId}/end`

`POST /ledger/bank-balance/coverage-obligations/{obligationId}/end` ends an open obligation `ABANDONED_HISTORY` of a generation that is not the one of the state, retires that generation when a release before left it unretired, and abandons the open late works and recount works of that generation, none of the current one. It needs `admin` and follows the rules of the approval above. It answers 404 `OBLIGATION_NOT_FOUND`, and 409 `OBLIGATION_NOT_ENDABLE` for an obligation that is not open, not of an abandoned history, or whose generation is the one of the state.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `requestId` | `string` |
| `revision` | `int64` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of APPROVE_CANDIDATE, RECORD_FINDING_EVENTS, DISPOSE_READS, RESTART_HISTORY, END_OBLIGATION` |
| `eligibility` | `string` |
| `lateWorksAbandoned` | `int64` |
| `obligationId` | `int64` |
| `recountWorksAbandoned` | `int64` |
| `requestId` | `string` |
| `revision` | `int64` |
| `target` | `string` |

### POST `/ledger/bank-balance/differences/{differenceId}/investigate`

`POST /ledger/bank-balance/differences/{differenceId}/investigate` and `/resolve` move a balance difference on with `reasonCode`, `reason` and, to resolve, the evidence in `reference`, and the staff member from `X-JayPay-Staff`.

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

### POST `/ledger/bank-balance/integrity-findings/events`

`POST /ledger/bank-balance/integrity-findings/events` records one event of a person on 1 to 100 integrity findings at once, in `findingIds`, each once. `REPORTED` says where the incident is tracked, in `trackedAt`, 1 to 200 characters, and leaves each finding open. `ACCEPTED_AS_POSTED` accepts the lines as they were posted, with an `explanation` of 1 to 1000 characters, and closes each finding; the days the lines can change are then recounted from their closed ledger. It needs `admin` and follows the rules of `POST /ledger/bank-balance/checkpoints/candidates/{candidateId}/approval`. The request is taken or refused whole. It answers 400 `INVALID_FINDING_EVENT`, `INVALID_FINDING_IDS`, `INVALID_TRACKED_AT` or `INVALID_EXPLANATION` for a field that is not as above, 400 `TRACKED_AT_REQUIRED` for a report without `trackedAt`, 400 `EXPLANATION_REQUIRED` for an acceptance without `explanation`, 404 `FINDING_NOT_FOUND` when an id names no finding, and 409 `FINDING_CLOSED` when an event already closed one of them. `recountWorkId` is null for a report, and for an acceptance without a completed day to recount.

Request body: `object`

| Field | Type |
| --- | --- |
| `event` | `one of REPORTED, ACCEPTED_AS_POSTED` |
| `explanation` | `string` |
| `findingIds` | `array` |
| `reason` | `string` |
| `requestId` | `string` |
| `revision` | `int64` |
| `trackedAt` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of APPROVE_CANDIDATE, RECORD_FINDING_EVENTS, DISPOSE_READS, RESTART_HISTORY, END_OBLIGATION` |
| `batchId` | `int64` |
| `eligibility` | `string` |
| `event` | `one of REPORTED, ACCEPTED_AS_POSTED` |
| `findingIds` | `array` |
| `recountWorkId` | `int64, null` |
| `requestId` | `string` |
| `revision` | `int64` |
| `target` | `string` |

### POST `/ledger/clearing/direct-top-ups/{requestId}/settle`

`POST /ledger/clearing/direct-top-ups/{requestId}/settle` closes an open direct top-up once, with `outcome`, `reasonCode`, `reason` and the evidence in `reference`, and the staff member from `X-JayPay-Staff`. `RECEIVED_BY_THE_BANK` debits `BANK` and `WRITTEN_OFF` debits `ADJUSTMENTS`, and both credit `DIRECT_TOP_UP_CLEARING` of that top-up with the open amount, under the entry `direct-top-up-settlement:<requestId>`, with a row of `ledger_adjustment`. The balance of the member does not change. It waits for approval by the open amount like an adjustment and then answers 202 with the approval. It answers 400 `SETTLEMENT_OUTCOME_UNKNOWN` for another outcome, 400 `EVIDENCE_REQUIRED` without `reference`, 409 `CLEARING_ITEM_NOT_OPEN` when no positive amount is open under that request id, and 409 `APPROVAL_ALREADY_OPEN` while a settlement of it waits. Decision [0113](decisions/archive/0.17.0/0113-a-direct-top-up-that-stays-in-its-clearing-account-is-listed-and-a-person-settles-it-once-with-evidence.md).

Request body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `one of RECEIVED_BY_THE_BANK, WRITTEN_OFF` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `adjustmentId` | `int64` |
| `amount` | `int64` |
| `approvalId` | `int64, null` |
| `entryKey` | `string` |
| `outcome` | `one of RECEIVED_BY_THE_BANK, WRITTEN_OFF` |
| `requestId` | `string` |

### POST `/ledger/entries-not-posted/{defectId}/close`

`POST /ledger/entries-not-posted/{defectId}/close` lets a staff member close a row of `GET /ledger/entries-not-posted` once the defect is fixed and what the entry stood for is settled, with `reasonCode`, `reason` and the staff member from `X-JayPay-Staff`. The row keeps the staff member, the reason code, the reason and the reference, leaves the list and is no longer counted by `jaypay_entries_not_posted`. The same entry met again at the same place starts a new row. A row that was closed before answers 409 `ENTRY_NOT_POSTED_CLOSED`, and an unknown id 404 `ENTRY_NOT_POSTED_NOT_FOUND`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `reasonCode` | string | yes |
| `reason` | string | yes |
| `reference` | string | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `defectId` | integer | yes |

### POST `/ledger/holds`

`POST /ledger/holds` sets an amount of a wallet, or of what a merchant is owed, aside without moving it. The gateway does not route it, and only a service the ledger lets hold money, payment-service, opens one: the service names itself in `X-JayPay-Service`, a request without the header answers 403 `SERVICE_NOT_NAMED` and another service answers 403 `HOLDS_NOT_FOR_THIS_SERVICE`. `accountType` is `WALLET` with the member number as `accountOwner`, or `MERCHANT_PAYABLES` with the merchant number, written without leading zeros. For a wallet `counterLines` say where a capture of the hold will credit the amount: each line is on `MERCHANT_PAYABLES`, with the merchant as `accountOwner`, or on `FEE_REVENUE`, has an amount from 1, no two lines name one account, and the lines add up to `amount`. A hold on `MERCHANT_PAYABLES` is released or expires and is never captured, so it has no `counterLines`. Anything else answers 400 `INVALID_HOLD`. The order of the lines is not part of the content of a hold.

The hold raises what the wallet reserves, and every debit of the wallet takes only the balance less what is reserved. No ledger entry is written and the balance does not change. A wallet with less available than the amount answers 409 `NOT_ENOUGH_AVAILABLE`, and a member without a wallet 404 `WALLET_NOT_FOUND`. A hold on `MERCHANT_PAYABLES` raises `reserved` of the balance row of the merchant the same way, and a merchant that is owed less than the amount after its open holds, or nothing, answers 409 `NOT_ENOUGH_AVAILABLE`. A payout, or a refund before the payout, that would leave the merchant owed less than its open holds set aside answers 409 `MERCHANT_MONEY_HELD`, and a merchant without an open hold is debited as before. A repeat with the same `holdKey` and the same content answers the hold as it is now and reserves nothing more, and the same `holdKey` with other content answers 409 `HOLD_KEY_REUSED`. While `LEDGER_HOLDS_OPEN` is not `true` it answers 409 `HOLDS_NOT_OPEN`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `amount` | integer | yes |
| `expiresInSeconds` | integer | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | no |
| `counterLines[].amount` | integer | yes |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `authorized` | integer | yes |
| `captured` | integer | yes |
| `released` | integer | yes |
| `remaining` | integer | yes |
| `status` | one of OPEN, CAPTURED, RELEASED, EXPIRED | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | yes |
| `counterLines[].amount` | integer | yes |
| `expiresAt` | instant | yes |
| `openedAt` | instant | yes |
| `openedBy` | string | yes |
| `endedAt` | instant | no |
| `endedBy` | string | no |
| `endedReason` | string | no |
| `entryKey` | string | no |

### POST `/ledger/holds/{holdKey}/capture`

`POST /ledger/holds/{holdKey}/capture` moves what an open hold set aside to the accounts its counter lines name. It takes no body, and the same services call it as open a hold. In one transaction the hold becomes `CAPTURED` with `captured` equal to what remained, the wallet loses the amount from its balance and from what it reserves and records `wallet-hold-captured`, and the ledger records one entry under `hold:` and the hold key, which the answer names as `entryKey`. A repeat answers the captured hold and moves nothing. A hold that ended in another way answers 409 `HOLD_NOT_OPEN`, a hold past `expiresAt` answers 409 `HOLD_PAST_ITS_TIME` and stays open until it is released or expires, a hold on `MERCHANT_PAYABLES` answers 409 `HOLD_NOT_CAPTURABLE` and stays open, and an unknown key answers 404 `HOLD_NOT_FOUND`. It answers while `LEDGER_HOLDS_OPEN` is not `true`.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `authorized` | integer | yes |
| `captured` | integer | yes |
| `released` | integer | yes |
| `remaining` | integer | yes |
| `status` | one of OPEN, CAPTURED, RELEASED, EXPIRED | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | yes |
| `counterLines[].amount` | integer | yes |
| `expiresAt` | instant | yes |
| `openedAt` | instant | yes |
| `openedBy` | string | yes |
| `endedAt` | instant | no |
| `endedBy` | string | no |
| `endedReason` | string | no |
| `entryKey` | string | no |

### POST `/ledger/holds/{holdKey}/release`

`POST /ledger/holds/{holdKey}/release` ends an open hold and gives what it set aside back to what is available. It takes no body, and the same services call it as open a hold. The hold becomes `RELEASED` with `released` equal to what remained, the service as `endedBy` and `RELEASED_BY_THE_CALLER` as `endedReason`. A repeat answers the released hold and changes nothing. A hold that ended in another way, an expired one too, answers 409 `HOLD_NOT_OPEN`, and an unknown key 404 `HOLD_NOT_FOUND`. It answers while `LEDGER_HOLDS_OPEN` is not `true`, so that a hold opened before the switch was turned off can still be released.

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `authorized` | integer | yes |
| `captured` | integer | yes |
| `released` | integer | yes |
| `remaining` | integer | yes |
| `status` | one of OPEN, CAPTURED, RELEASED, EXPIRED | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | yes |
| `counterLines[].amount` | integer | yes |
| `expiresAt` | instant | yes |
| `openedAt` | instant | yes |
| `openedBy` | string | yes |
| `endedAt` | instant | no |
| `endedBy` | string | no |
| `endedReason` | string | no |
| `entryKey` | string | no |

### POST `/ledger/open-holds/{holdKey}/release`

`POST /ledger/open-holds/{holdKey}/release` lets a staff member end an open hold that is past its time and that the worker did not expire, with `reasonCode`, `reason` and the staff member from `X-JayPay-Staff`. The hold becomes `RELEASED` with `released` equal to what remained, `staff:` and the staff member as `endedBy` and `RELEASED_BY_STAFF` as `endedReason`, and what it set aside is available again. The row of the hold keeps the reason code, the reason and the reference. A hold that is not open, one a staff member released before too, answers 409 `HOLD_NOT_OPEN`, a hold that is not past its time 409 `HOLD_NOT_PAST_ITS_TIME`, because its service can still capture it, and an unknown key 404 `HOLD_NOT_FOUND`. When the wallet reserves less than the hold sets aside it answers 409 `RESERVED_LESS_THAN_THE_HOLD`: count the wallet again with `POST /ledger/wallets/reserved/recount`, then release. No ledger entry is written and no money moves.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `reasonCode` | string | yes |
| `reason` | string | yes |
| `reference` | string | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `holdKey` | string | yes |
| `accountType` | string | yes |
| `accountOwner` | string | yes |
| `currency` | string | yes |
| `authorized` | integer | yes |
| `captured` | integer | yes |
| `released` | integer | yes |
| `remaining` | integer | yes |
| `status` | one of OPEN, CAPTURED, RELEASED, EXPIRED | yes |
| `counterLines` | list of object | yes |
| `counterLines[].accountType` | string | yes |
| `counterLines[].accountOwner` | string | yes |
| `counterLines[].amount` | integer | yes |
| `expiresAt` | instant | yes |
| `openedAt` | instant | yes |
| `openedBy` | string | yes |
| `endedAt` | instant | no |
| `endedBy` | string | no |
| `endedReason` | string | no |
| `entryKey` | string | no |

### POST `/ledger/payment-records`

`POST /ledger/payment-records` answers, for the debit of each payment named in `debitRequestIds`, what the ledger keeps of it: its wallet change, its command, its void, its entry and the event of its wallet. It is a question and changes nothing: the ids are in the body because 200 of them do not fit a path. All of them are read in one transaction that sees one state of the ledger, taken at `readAt`, and `watermark` is the oldest transaction that was still running then. The gateway does not route it, and only payment-service may ask: any other caller gets 403 `PAYMENTS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The [check of the payments against the ledger](flow-states.md#check-of-the-payments-against-the-ledger) asks it. `debitRequestIds` that are missing, empty, more than 200, repeated or not well formed answer 400 `INVALID_DEBIT_REQUEST_IDS`.

`payments` has one item for each id, in the order of the ids and not in that of the question. Its `records` is:

- `NOTHING` when the ledger has no record of the id. A hold or its capture under the same key is not a record of the debit.
- `DEBITED` when the wallet change, the command, the entry and the event tell one payment. `payerId`, `merchantId`, `price`, `fee` and `currency` are those of the entry, or, for the merchant of a payment whose whole price is the fee, of the event, and the fingerprint of the command confirms them.
- `FAILED` when the ledger refused the debit, and `VOIDED` when it was asked to be void before it was debited. Neither has an entry. `payerId`, `price` and `currency` are in the answer, and `merchantId` and `fee` are `null`, because the ledger keeps the two only of a debit it made.
- `DISAGREES` for anything else. `evidence` then holds what was read and `reason`, the first rule that did not hold, and the fields of the payment are `null`. In every other answer `evidence` is `null`.

Every record is required, however old the debit is, so one that a release recorded before it wrote commands or events disagrees, see the [limitations](limitations.md#money-service).

| `reason` | What did not hold |
| --- | --- |
| `ANOTHER_FLOW` | A command, or a wallet change that adds money, tells that the id is of another movement, such as a top-up or a remittance, or that another service sent it. `evidence` names its commands alone, without the member or the amount |
| `NO_WALLET_CHANGE` | There is a command, a void, an entry or an event, and no wallet change |
| `WALLET_CHANGE_NOT_OF_A_DEBIT` | The wallet change is not a decrease of more than zero that succeeded, failed or was voided |
| `NO_COMMAND` | The command that ended the debit is missing, `PAYMENT` or, for a voided one, `REVERSAL` |
| `COMMAND_OF_ANOTHER_RESULT` | A command names another result than the wallet change, or other entries than the debit has |
| `COMMAND_OF_OTHER_CONTENT` | The fingerprint of a command is not the one of this payer, price, merchant and fee |
| `NO_ENTRY` | The debit succeeded and has no entry |
| `ENTRY_NOT_EXPECTED` | The debit failed or was voided and has an entry |
| `ENTRY_NOT_OF_THE_PAYMENT` | The lines are not the debit of the price from the payer, to the merchant and the fee revenue in KRW |
| `NO_EVENT` | The debit succeeded and its wallet has no `wallet-paid` event for it |
| `EVENT_NOT_OF_THE_PAYMENT` | The event tells another payer, merchant, price or id, or a debit that failed or was voided has one |

Without a command nothing may tell whose debit it was. When no `wallet-paid` event, no void payment-service sent and no line to a merchant or to the fee revenue ties the records to a payment, `evidence` keeps the type, the status and the times and leaves out what could be of another flow: `membershipId` and `amount` of the wallet change are `null` and `lines` is empty, with `lineCount` telling how many there are.

`evidence` shows at most 4 lines of the entry and 4 entry keys of a command, each key cut at 255 characters, and `lineCount` and `entryKeyCount` tell how many there are.

`payout` tells what the ledger keeps of the payout of the payment, whatever `records` says of the debit, and is `null` when it keeps nothing or the id is not `payment-<payment number>-decrease`. A stop, a cancellation and a hold of evidence are not in it. Its `records` is:

- `KEPT` when every entry of the payout has the lines the payout gives it. `amount` is what the merchant was owed, `offset` the part that settled what the merchant owes, and `sent` the rest, which goes to the bank. `fee` is the fee `payout_obligation` keeps for the payment, read in the same transaction as the entries, and `null` when it keeps no row for the payment or a row without a fee, as for a payout from before the ledger kept one. `confirmed` tells whether the entry that confirms the transfer the payment is in now is there, and `returned` whether the entry that takes that one back is: `confirmed:payout:<payment number>` and `returned:payout:<payment number>` for the first transfer, and both with `:batch:<batchId>` at the end for a batch that sends the payment again after a return. `sentBefore` counts the earlier transfers of the payment that moved and came back, each of which has both of its entries, so a payment the bank returned once and that is in no later batch reads `confirmed` and `returned` with 0, and one that a later batch took reads 1. A payout with nothing to send is never confirmed. `paidAgain` names each further transfer the bank made for it, by its request id, and whether it was `recovered`.
- `DISAGREES` for anything else. `evidence` names the first entry that did not hold with `entryKey`, shows it when it exists, and the other fields are `null` and `paidAgain` is empty.

| `payout.evidence.reason` | What did not hold |
| --- | --- |
| `NO_PAYOUT` | There is a confirmation, a return or a claim for a second payment, and no entry of the payout |
| `NO_CONFIRMATION` | There is a return or a second payment of a payout that is not confirmed |
| `NO_ENTRY` | A claim for a second payment is open or recovered without the entry that says so |
| `ENTRY_OF_OTHER_LINES` | The lines of the entry are not those of this payout, its merchant and its amount, or the entry should not exist |

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `debitRequestIds` | `list of string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `payments` | `list of object` |
| `payments[].currency` | `string` |
| `payments[].debitRequestId` | `string` |
| `payments[].evidence` | `object` |
| `payments[].evidence.commands` | `list of object` |
| `payments[].evidence.commands[].caller` | `string` |
| `payments[].evidence.commands[].entryKeyCount` | `int64` |
| `payments[].evidence.commands[].entryKeys` | `list of string` |
| `payments[].evidence.commands[].operation` | `string` |
| `payments[].evidence.commands[].recordedAt` | `instant` |
| `payments[].evidence.commands[].result` | `string` |
| `payments[].evidence.commands[].scope` | `one of CHANGE, REVERSAL` |
| `payments[].evidence.entry` | `object` |
| `payments[].evidence.entry.lineCount` | `int64` |
| `payments[].evidence.entry.lines` | `list of object` |
| `payments[].evidence.entry.lines[].accountOwner` | `string` |
| `payments[].evidence.entry.lines[].accountType` | `string` |
| `payments[].evidence.entry.lines[].amount` | `int64` |
| `payments[].evidence.entry.lines[].currency` | `string` |
| `payments[].evidence.entry.recordedAt` | `instant` |
| `payments[].evidence.event` | `object` |
| `payments[].evidence.event.amount` | `int64` |
| `payments[].evidence.event.membershipId` | `string` |
| `payments[].evidence.event.merchantId` | `string` |
| `payments[].evidence.event.recordedAt` | `instant` |
| `payments[].evidence.reason` | `string` |
| `payments[].evidence.walletChange` | `object` |
| `payments[].evidence.walletChange.amount` | `int64` |
| `payments[].evidence.walletChange.changeType` | `string` |
| `payments[].evidence.walletChange.membershipId` | `string` |
| `payments[].evidence.walletChange.requestedAt` | `instant` |
| `payments[].evidence.walletChange.status` | `string` |
| `payments[].fee` | `int64` |
| `payments[].merchantId` | `string` |
| `payments[].payerId` | `string` |
| `payments[].payout` | `object` |
| `payments[].payout.amount` | `int64` |
| `payments[].payout.confirmed` | `boolean` |
| `payments[].payout.evidence` | `object` |
| `payments[].payout.evidence.entry` | `object` |
| `payments[].payout.evidence.entry.lineCount` | `int64` |
| `payments[].payout.evidence.entry.lines` | `list of object` |
| `payments[].payout.evidence.entry.lines[].accountOwner` | `string` |
| `payments[].payout.evidence.entry.lines[].accountType` | `string` |
| `payments[].payout.evidence.entry.lines[].amount` | `int64` |
| `payments[].payout.evidence.entry.lines[].currency` | `string` |
| `payments[].payout.evidence.entry.recordedAt` | `instant` |
| `payments[].payout.evidence.entryKey` | `string` |
| `payments[].payout.evidence.reason` | `string` |
| `payments[].payout.fee` | `int64` |
| `payments[].payout.merchantId` | `string` |
| `payments[].payout.offset` | `int64` |
| `payments[].payout.paidAgain` | `list of object` |
| `payments[].payout.paidAgain[].recovered` | `boolean` |
| `payments[].payout.paidAgain[].requestId` | `string` |
| `payments[].payout.records` | `one of KEPT, DISAGREES` |
| `payments[].payout.returned` | `boolean` |
| `payments[].payout.sentBefore` | `int64` |
| `payments[].payout.sent` | `int64` |
| `payments[].price` | `int64` |
| `payments[].records` | `one of NOTHING, DEBITED, FAILED, VOIDED, DISAGREES` |
| `readAt` | `instant` |
| `watermark` | `string` |

### POST `/ledger/payout-blocks`

`POST /ledger/payout-blocks` stops the payouts for a staff member: every payout, or the payouts of the merchant in `merchantId`. Only payment-service calls it, the gateway does not route it, and the refusals of the caller are those of [`GET /ledger/payout-control`](#get-ledgerpayout-control). It takes `{"commandKey":"<key>","merchantId":"<member number>","staff":"<staff member>","reasonCode":"<code>","reason":"<reason>","reference":"<reference>"}`. `staff` is read from the body, because only a gateway may send `X-JayPay-Staff`, and a body without one answers 403 `STAFF_NOT_NAMED`. The cause of the block is always `STAFF`, whatever the body sends. `commandKey`, 1 to 64 letters, digits, `-` or `_`, is the identity of the command: the same key with the same content answers what the first answered and changes nothing, and another content under the key answers 409 `COMMAND_KEY_REUSED`. A key that is not well formed answers 400 `INVALID_COMMAND_KEY`. The stop locks the control row, raises its revision and answers `outcome` `OPENED` with the new block, or `OBSERVED` with the block that was open for that scope, on which the command is kept as one more event. The stop is in force once this answers 200: a new entry of `POST /ledger/payouts` in flight ends first, and one that waited reads the stop. 503 `PAYOUT_COMMAND_NOT_COMMITTED` says that the control row was not given within 5 seconds and nothing changed, so the same command is sent again, and 503 `PAYOUT_CONTROL_NOT_READ` that the row is missing.

Request body: `object`

| Field | Type |
| --- | --- |
| `commandKey` | `string` |
| `merchantId` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `staff` | `string` |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `blockId` | integer | yes |
| `outcome` | OPENED, OBSERVED, LIFTED | yes |
| `scope` | GLOBAL, MERCHANT | yes |
| `merchantId` | string | no |
| `cause` | STAFF | yes |
| `incarnation` | string | yes |
| `revision` | integer | yes |
| `runId` | integer | no |

### POST `/ledger/payout-blocks/{blockId}/lift`

`POST /ledger/payout-blocks/{blockId}/lift` lifts one block that staff opened. Only payment-service calls it, as [`POST /ledger/payout-blocks`](#post-ledgerpayout-blocks), with the same `commandKey`, `staff`, `reasonCode`, `reason` and `reference`, and with the `revision` and `incarnation` of the control as the staff member read them. It closes the block of the path and no other, raises the revision and answers `outcome` `LIFTED`. It answers 409 `STALE_EVIDENCE` when the control is at another revision or incarnation than the one sent, 409 `PAYOUT_BLOCK_NOT_OPEN` for a block lifted before, 409 `PAYOUT_BLOCK_NOT_OF_STAFF` for a block of the cause `LEDGER` or `EVIDENCE_GAP`, which no staff member lifts by this route, 404 `PAYOUT_BLOCK_NOT_FOUND`, 400 `INVALID_BLOCK_ID` and 400 `INVALID_CONTROL_SEEN` when `revision` or `incarnation` is missing or unreadable. A refusal is kept under the `commandKey` like a lift: the same command sent again answers the same refusal and never lifts a block opened since, so a lift that was refused is sent again under a new key after the control was read again. 503 `PAYOUT_COMMAND_NOT_COMMITTED` and `PAYOUT_CONTROL_NOT_READ` are those of the stop.

Request body: `object`

| Field | Type |
| --- | --- |
| `commandKey` | `string` |
| `incarnation` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `revision` | `int64` |
| `staff` | `string` |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `blockId` | integer | yes |
| `outcome` | OPENED, OBSERVED, LIFTED | yes |
| `scope` | GLOBAL, MERCHANT | yes |
| `merchantId` | string | no |
| `cause` | STAFF | yes |
| `incarnation` | string | yes |
| `revision` | integer | yes |
| `runId` | integer | no |

### POST `/ledger/payout-blocks/{blockId}/lift-by-reconciliation`

`POST /ledger/payout-blocks/{blockId}/lift-by-reconciliation` lifts one block of the cause `LEDGER` by a reconciliation of the ledger that it starts. Only payment-service calls it, as [`POST /ledger/payout-blocks`](#post-ledgerpayout-blocks), with the same `commandKey`, `staff`, `reasonCode`, `reason` and `reference`. The command is kept before the ledger is read, and the read starts after it and joins no read asked for before. The block of the path closes, with `outcome` `LIFTED` and the `runId` of the read, only when the read is complete, passes and finds nothing, saw the incarnation and the revision that the control still has when the result is kept, and ran the algorithm the control accepts. It closes no other block: an evidence gap waits for a run of its own. Every other end keeps the block and is kept under the `commandKey`: 409 `LEDGER_MISMATCH_FOUND`, 409 `RECONCILIATION_NOT_A_PROOF` for a read of an empty ledger, 409 `STALE_EVIDENCE` when a stop, a lift, a finding or a correction of the ledger raised the revision during the read, 409 `RECONCILIATION_ALGORITHM_NOT_SUPPORTED`, 503 `LEDGER_NOT_READ_FOR_THE_LIFT` when the read did not complete, 409 `PAYOUT_BLOCK_NOT_OF_THE_LEDGER` for a block of the cause `STAFF` or `EVIDENCE_GAP`, 409 `PAYOUT_BLOCK_NOT_OPEN` and 404 `PAYOUT_BLOCK_NOT_FOUND`. The same command sent again answers what was kept and starts no read, so a lift that was refused is asked again under a new key. While the read of a command has not ended, the same command answers 409 `PAYOUT_LIFT_NOT_ENDED`, and one whose read never ended is given up a minute after it was asked and then answers 503 `LEDGER_NOT_READ_FOR_THE_LIFT`. One instance reads for one lift at a time: a second command answers 429 `PAYOUT_LIFT_IN_PROGRESS` with `Retry-After`, is not kept and is sent again under the same key. The answer comes within the budget of a read asked for and the 5 seconds a command waits for the control row. 400 `INVALID_BLOCK_ID`, 400 `INVALID_COMMAND_KEY`, 409 `COMMAND_KEY_REUSED`, 503 `PAYOUT_COMMAND_NOT_COMMITTED` and `PAYOUT_CONTROL_NOT_READ` are those of the stop.

Request body: `object`

| Field | Type |
| --- | --- |
| `commandKey` | `string` |
| `reason` | `string` |
| `reasonCode` | `string` |
| `reference` | `string` |
| `staff` | `string` |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `blockId` | integer | yes |
| `outcome` | LIFTED | yes |
| `scope` | GLOBAL | yes |
| `merchantId` | string | no |
| `cause` | LEDGER | yes |
| `incarnation` | string | yes |
| `revision` | integer | yes |
| `runId` | integer | yes |


### POST `/ledger/payout-batches`

Asks for the batch of a merchant for a day, one transfer for many payouts, see [0291](decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). The six routes under `/ledger/payout-batches` are internal, have no gateway mapping and are registered only with `MONEY_PAYOUT_DISPATCH_GRANTS=true`. Only a verified direct payment-service request reaches them, and for the [grant](#post-ledgerpayout-batchesdispatch-grants) and the [evidence](#post-ledgerpayout-batchesevidence) only one of banking-service. A caller that is not verified gives 403, and a body over 4096 bytes, an unknown field or a value out of form gives 400.

Request body: `object`

| Field | Type |
| --- | --- |
| `merchantId` | `string` |
| `payoutDay` | `string` |
| `accountId` | `string` |
| `currency` | `string` |

`payoutDay` is today in the business time zone, as `YYYY-MM-DD`. `accountId` is the `accountId` of the [payout account](#get-bankingpayout-accountsmerchantid) of the merchant. The request names no payment and no amount. The ledger takes every payout it recorded [for a batch](#post-ledgerpayout-batchespayouts) that sends money and is in no batch that is open or moved, and closes that target in the request: it keeps the place of the last payout, the count and the sum. A payout recorded later waits for the next payout day. The request ends there, and a job [fills the draft and makes the batch](flow-states.md#the-draft-of-a-batch). Send the same request again to read how far it is.

A 200 carries `decision`:

| `decision` | With | Meaning |
| --- | --- | --- |
| `MAKING` | `draft` | The merchant has a draft, which this request opened or an earlier one did, also for another day. It is no batch: nothing can be granted or sent for it |
| `BATCH_OF_THE_DAY` | `batch` | The merchant has a batch of this day, open or closed. The repeat of a request gets it once the draft is whole, under a stop too |
| `OPEN_BATCH` | `batch` | A batch of an earlier day is open, so none is made |
| `NOTHING_TO_SEND` | | No recorded payout waits for a batch |
| `WAITS` | `reason`, `since`, `amount`, `waitsFor` | No batch is made. `waitsFor` names the earlier batch of `LAST_BATCH_UNFINISHED` and is null for the other reasons. `since` is when the merchant began to wait for this reason, and `amount` what the batch would send |
| `BLOCKED` | | The payout control lets no payout of this merchant through. `GET /ledger/payout-control` says why |

| `reason` | What ends it |
| --- | --- |
| `DRAFT_STOPPED` | The job found a payment, a count or a sum that is not as recorded, see [the draft](flow-states.md#the-draft-of-a-batch). An operator has it [checked again](#post-ledgerpayout-progressbatchesbatchidrecheck) once the cause is gone |
| `HELD_BY_EVIDENCE` | A batch of the merchant has a [hold](#post-ledgerpayout-batchesevidence). One with the reason `PAYOUTS_DO_NOT_MATCH` ends when a [check](#post-ledgerpayout-progressbatchesbatchidrecheck) finds every payment as recorded. The others end when [one person asks to release them and another approves](#post-ledgerpayout-progressbatchesbatchidhold-release) |
| `LAST_BATCH_UNFINISHED` | The job confirms, reverses or releases the rest of the payments of the batch in `waitsFor`, see [the work on them](flow-states.md#the-work-on-the-payments-of-a-batch) |
| `TOO_MANY_PAYMENTS` | More than 10,000 payments are ready, and no batch is made of a part of them. Nothing yet, see [0291](decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md) |
| `NEW_ACCOUNT_NEEDED` | The merchant changes its payout account to another one than the bank refused. After a return the payout account has to be another one than the money came back from, whenever it was designated |
| `RETURN_NOT_ON_THE_STATEMENT` | The bank sent a batch of the merchant back, its payments are in no later batch, and no line of a bank statement agrees with the return, or the line that agreed was changed. The statement of that day ends it. See [money that came back](flow-states.md#money-that-came-back-leaves-again) |
| `OWES_MORE` | Later sales bring what is sent up to what the merchant owes |
| `LIMIT_NOT_APPROVED`, `OVER_THE_MAXIMUM` | Two people approve a larger batch, see [the runbook](runbooks/payout-budget-limits.md#the-limits-of-a-batch) |
| `OF_ANOTHER_INCARNATION` | A payout was recorded before the ledger was restored. Nothing yet, see [#911](https://github.com/chrysaor/jaypay-rs/issues/911) |

`draft` has `batchId`, the number the batch will have, `merchantId`, `currency`, `payoutDay`, `state`, `payments` and `amount` as far as they are in, `ofPayments` and `ofAmount`, the target, `queuedAt`, `servedAt`, when the job last worked on it, and `droppedBecause`. `state` is `FILLING`, or `EMPTYING` after the draft was dropped for the reason in `droppedBecause`. A dropped draft is emptied, and the request after that closes a new target or says why the merchant waits.

`batch` has `batchId`, `merchantId`, `currency`, `payoutDay`, `amount`, the number of `payments`, `madeAt`, `state`, which is `OPEN`, `MOVED`, `REFUSED`, `CANCELLED` or `NOT_SENT`, `closedAt` and `ofTheAccount`, which tells of a refused batch whether the account was the reason. `transactionNumber` is the number under which the bank booked how the batch ended, `returnNumber` that of a return, and both are null before. A batch that was not sent never gets a number. `held` is null or has `since`, `reason`, `toldKind` and `toldNumber`, see [the evidence](#post-ledgerpayout-batchesevidence). `work` and `waitsFor` are those of [`GET /ledger/payout-batches/{batchId}`](#get-ledgerpayout-batchesbatchid). A day that is not today and has no batch gives 409. 503 means that nothing is known to have changed, and the same request can be sent again.

### POST `/ledger/payout-batches/dispatch-grants`

Permits banking-service to send a batch. It works like the [dispatch grant of one payout](#post-ledgerpayoutsdispatch-grants), with the batch in the place of the payment.

Request body: `object`

| Field | Type |
| --- | --- |
| `batchId` | `string` |
| `merchantId` | `string` |
| `accountId` | `string` |
| `attemptKey` | `string` |
| `payoutDay` | `string` |
| `amount` | `integer` |
| `currency` | `string` |
| `controlIncarnation` | `string` |
| `controlRevision` | `integer` |
| `callId` | `string` |

`attemptKey` is `payout-batch-` and the `batchId`. `payoutDay` has to be the day of the batch. The control values are the current ones. The first grant stores the account and the control revision and adds the amount to the usage of the round and to what is unresolved. An exact repeat for an open batch answers `GRANTED_NOW` again, with the `controlRevision` of the first grant and without another charge. A granted batch that is closed or [held](#post-ledgerpayout-batchesevidence) answers `INQUIRE_ONLY`. So does a granted batch that sends returned money again once the line of that return no longer agrees with a statement, because the transfer may have left already. A stop, a deciding run, older control values, other terms, another account, a batch above the largest amount of its merchant, a merchant with a held batch, a first grant while the [work](flow-states.md#the-work-on-the-payments-of-a-batch) on another batch of the merchant is not done, and a limit without room give 409.

### POST `/ledger/payout-batches/evidence`

Takes what the bank did with a batch. The body has the terms of the grant, with the control values of the reservation and without `callId` and `payoutDay`, and the evidence.

Request body: `object`

| Field | Type |
| --- | --- |
| `batchId` | `string` |
| `merchantId` | `string` |
| `accountId` | `string` |
| `attemptKey` | `string` |
| `amount` | `integer` |
| `currency` | `string` |
| `controlIncarnation` | `string` |
| `controlRevision` | `integer` |
| `kind` | `string` |
| `transactionNumber` | `string` |
| `returnNumber` | `string` |
| `returnRequestId` | `string` |
| `ofTheAccount` | `boolean` |
| `holdNumber` | `integer` |
| `sentBack` | `string` |

| `kind` | With | What the ledger does, in one transaction |
| --- | --- | --- |
| `MOVEMENT` | `transactionNumber` | Books the amount out of the bank in one entry, closes the batch as `MOVED`, frees what was unresolved and puts the confirmation of the payments on the list |
| `REFUSAL` | `transactionNumber`, `ofTheAccount` | Closes the batch as `REFUSED`, frees what was unresolved and puts the release of the payments to a later batch on the list |
| `CANCELLATION` | `transactionNumber` | As a refusal, as `CANCELLED` |
| `NOT_SENT` | Nothing. banking-service says from its own records that the batch never went to the bank, so there is no number of the bank | As a refusal, as `NOT_SENT`, also for a batch without a grant, which had nothing unresolved. The batch, the merchant, the amount and the currency have to be right, and the account when the batch was granted. The control values are not compared, because banking-service may have lost the answer of the grant |
| `RETURN` | `transactionNumber` of the movement, `returnNumber` and `returnRequestId`, the number and the request under which the bank booked the money back | Books the amount back in one entry and puts the reversal of every confirmation on the list. The batch stays `MOVED` and its payments are in no later batch |
| `HOLD` | `holdNumber`, the number banking-service gave this hold among the holds of the batch, 1 or more, and `sentBack`, what the records of the bank say of money it sent back for this transfer: `NOTHING` when it sent none back, `AWAITS_RETURN` when the one `RETURN` that banking-service told or will tell accounts for what came back, also while that return is not proven yet or came in part, and `BEYOND_THE_RETURN` when banking-service queued a `RETURN` and the return it can prove now is another one or none. `cancelledNumber`, a number above 0 as a string, only when a cancel that staff asked of the bank [is confirmed](#post-bankingpayout-batchesbatchidcancel-requests) as the hold is made | Holds the batch under the next number of the ledger and keeps `sentBack` and `cancelledNumber` with the hold. Of its terms only the batch and the merchant are compared. Without `holdNumber`, without `sentBack` or with a value of `sentBack` it does not know it answers 400, and so does another kind with `sentBack` or with `cancelledNumber` |

The payments follow in parts, see [the work on them](flow-states.md#the-work-on-the-payments-of-a-batch), so the time of the answer does not grow with the batch.

A 200 without a body means that the ledger holds this evidence, and a repeat gets it again and writes nothing. A 409 without a body means that the ledger did not take it. If the batch, its reservation or one of the terms is another, nothing is kept. If the terms are right and the evidence contradicts what the ledger holds, the ledger holds the batch itself. Its `reason` is `ANOTHER_OUTCOME` or `NUMBER_OF_ANOTHER_EVIDENCE`, `PAYOUTS_DO_NOT_MATCH` when the work found a payment that is not as recorded, and `TOLD_BY_BANKING` when banking-service sent the hold. `toldKind` and `toldNumber` keep the evidence that led to it.

A batch can have several holds, and the ledger numbers them from 1 in the order it kept them. A `HOLD` with a `holdNumber` the ledger has not kept for the batch is a new hold, also on a batch that is held already and on one whose holds were [released](#post-ledgerpayout-progressbatchesbatchidhold-release). The same `holdNumber` again writes nothing. A contradiction that the ledger finds itself is a new hold unless it kept one for the same reason and the same evidence before, open or released, so evidence that is sent again every 30 seconds does not hold a released batch again, and evidence that differs does. No hold is deleted: one that is over keeps its row with how it ended.

A hold for `PAYOUTS_DO_NOT_MATCH` can end with a [check](#post-ledgerpayout-progressbatchesbatchidrecheck), so it hides nothing the bank says. A `HOLD` or a contradiction that comes meanwhile takes its place with its own reason and gets the answer it gets on a batch that is not held. That hold does not end with the check.

A held batch takes no refusal, no cancellation and no `NOT_SENT`. It takes a movement while its `reason` is `TOLD_BY_BANKING`, and the return of a movement the ledger booked for every `reason`, and it stays held. Everything else gives 409 and, unless it takes the place of `PAYOUTS_DO_NOT_MATCH`, changes nothing. Its merchant gets no batch and no grant, and its amount counts as unresolved, until no hold of the batch is open. Entries that were written stay. Evidence is taken under a stop of the payouts and in a later round. 503 means that the outcome is not known, and the same request can be sent again.

### GET `/ledger/payout-batches/recorded/{paymentId}`

Says whether the ledger holds anything for the payout of one payment, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). A payment that the old sender never tried is put before the batches only when the ledger holds nothing for it, and this is where payment-service reads that.

`GET /ledger/payout-batches/recorded/<paymentId>?merchantId=<id>`, both numbers above zero. Called by payment-service only, another caller gets 403. Anything else is 400 without a body. 503 means that the control row or the database could not be read, and the request can be sent again. It writes nothing.

| Field | Type | Meaning |
| --- | --- | --- |
| `paymentId` | `string` | The payment that was asked about |
| `nothingRecorded` | `boolean` | `true` when the ledger has no payout for the payment, no entry of it, no command that records or confirms it, no row on the list of inputs, no handover, no reservation of a single grant and no hold on its evidence |
| `singleGrantsClosed` | `boolean` | [The single grant](flow-states.md#the-closure-of-the-single-grant) is closed |
| `payoutsStopped` | `boolean` | A block of the staff stops the payouts of the merchant |

The three are read in one transaction that holds the control row shared. `nothingRecorded` is evidence that lasts only while `payoutsStopped` is `true`: the ledger refuses to record a new payout of a merchant whose payouts are stopped, for the old sender and for a batch alike, and records one again once the stop is lifted. `singleGrantsClosed` says that the cutover has closed the single grant, which is not what keeps a payout from being recorded.

### POST `/ledger/payout-batches/handovers`

Hands one payout that was recorded for the old sender over to the batches, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073): the payment gets its row in `payout_batch_input`, after every payout the merchant has there, and a receipt in `payout_handover`. From then on the payout leaves in a batch and `POST /ledger/payouts/confirm` answers 409 `PAYOUT_EVIDENCE_REQUIRED` for it. Only payment-service calls it, with a proven identity, and the route exists only where the grants of the ledger are on. The ledger does not ask the bank: `attempts` is what the caller proved, see [what a transfer of the old sender proves](#get-bankingold-payout-sendertransfers).

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `paymentId` | `string` |
| `merchantId` | `string` |
| `sent` | `integer` |
| `currency` | `string` |
| `attempts` | `array of string` |
| `staff` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- `runId` is the UUID of the run of the cutover that hands the payout over. `sent` is the amount the ledger holds as to send, more than zero, and `currency` is `KRW`.
- `attempts` are the request ids of every attempt of the old sender that was proved not sent, 1 to 100, each once, each `settlement-<paymentId>` or `settlement-<paymentId>-<n>`.
- `staff`, `reasonCode` and `reason` name who decided and why. `reference` is optional.
- Anything else is 400 without a body. Another caller gets 403. 503 means that the control row or the database could not be read, and the same request can be sent again.

The answer is 200 with a `decision`.

| `decision` | With | Meaning |
| --- | --- | --- |
| `HANDED_OVER` | `runId`, `handedOverAt` | The ledger holds the handover. The same request gets the same answer again and writes nothing, also after the stop was lifted |
| `REFUSED` | `reason` | Nothing was written |

| `reason` | When |
| --- | --- |
| `HANDED_OVER_OTHERWISE` | The payout was handed over by another run, for another merchant or amount, or on other attempts |
| `SINGLE_GRANTS_NOT_CLOSED` | [The single grant](flow-states.md#the-closure-of-the-single-grant) is still open |
| `PAYOUTS_NOT_STOPPED` | No block of the staff stops the payouts of the merchant |
| `NO_PAYOUT_RECORDED` | The ledger has no payout for the payment |
| `PAYOUT_DIFFERS` | The merchant, the amount to send or the currency is another |
| `RECORDED_FOR_A_BATCH` | The payout is on the list already and was not handed over |
| `OF_ANOTHER_INCARNATION` | The payout was not recorded under the control row of now, or was proved from before the enforcement |
| `COMMAND_DIFFERS` | The command that recorded the payout is not the one a batch expects, such as one that payment-service did not send |
| `HAS_A_GRANT` | The payout has a reservation of a single grant or a hold on its evidence |
| `SETTLED` | The payout was confirmed or returned |
| `CLAIMED_AS_PAID_TWICE` | A claim on the bank says the payout was paid twice |

### POST `/ledger/payout-batches/payouts`

Records the payouts of up to 100 payments of one merchant for a batch, in one transaction, and answers each payment. The body must fit in 32768 bytes.

Request body: `object`

| Field | Type |
| --- | --- |
| `merchantId` | `string` |
| `payments` | `object[]` |

Each of `payments`:

| Field | Type |
| --- | --- |
| `paymentId` | `string` |
| `debitRequestId` | `string` |
| `amount` | `integer` |
| `fee` | `integer` |
| `offset` | `integer` |

The fields mean what they mean in [`POST /ledger/payouts`](#post-ledgerpayouts), and `fee` and `offset` may be left out. A payment that names a merchant, no payment, more than 100, or a `paymentId` or a `debitRequestId` that is there twice gives 400, and so does a value out of form in any payment. Nothing is recorded then.

A 200 has `merchantId` and `payments`, one answer for each payment in the order of the request. A recorded payout has the fields of the answer of [`POST /ledger/payouts`](#post-ledgerpayouts), with `recorded` as `NOW` or `BEFORE`. A refused one has `paymentId`, `error` and `message`, with the `error` that the other route answers with 409. A refused payment keeps no other one from being recorded.

- The payments are looked at in the order of the request and share what the merchant owes and is owed. An `offset` over what the ones before it left of the debt gets `OFFSET_OVER_THE_RECEIVABLE`, and a later payment that fits is recorded.
- The same payments can be sent again, also grouped in another way. What is recorded answers `BEFORE` with the same values, and what is not is looked at anew.
- A payout is marked once. One that was recorded by the other route gets `PAYOUT_RECORDED_OTHERWISE` here, and one that was recorded here gets it there.
- 503 means that nothing is known to have changed, and the same request can be sent again. It is also the answer when the payout control was not read.

### POST `/ledger/payout-batches/readiness`

Asks before the payouts are recorded whether a batch could be made, so that the money of a merchant that has to wait stays in its payables. It takes the fields of [`POST /ledger/payout-batches`](#post-ledgerpayout-batches), `payments`, the number of the payments that are not recorded yet, and `amount`, what is owed for them before anything is kept for what the merchant owes. Both are required and are zero together or above zero together, otherwise 400. The answer is one of the same decisions, with `READY` and the `amount` the batch would send when a draft could be opened, and `MAKING` while one is open. `TOO_MANY_PAYMENTS` counts these payments with the recorded ones. A payment that is kept whole for what the merchant owes sends nothing and is counted all the same, so close to the largest number the answer can be a wait that the recording would not have needed. A `READY` with zero means that everything is kept for what the merchant owes. A wait is kept as it is for the making.

Request body: `object`

| Field | Type |
| --- | --- |
| `merchantId` | `string` |
| `payoutDay` | `string` |
| `accountId` | `string` |
| `currency` | `string` |
| `payments` | `integer` |
| `amount` | `integer` |

### POST `/ledger/payout-progress/batches/{batchId}/hold-release`

`POST /ledger/payout-progress/batches/{batchId}/hold-release` asks to release the holds of a batch that are for what the bank said. An operator may send it through the gateway. It releases nothing by itself: it opens the approval `PAYOUT_HOLD_RELEASE` of [`GET /money/approvals`](#get-moneyapprovals), which needs a second person whatever the amount of the batch, and the holds end when another staff member [approves](#post-moneyapprovalsapprovalidapprove) it. The Payout batches page of the admin console sends the request and the Approvals page the approval. No person writes what the bank did: the ledger reads it from the evidence and the statements it holds.

The request names no hold. The ledger keeps the number of the last hold of the batch as `throughHold`, in the request and in `detail.throughHold` of the approval, so the record says how far the two people had seen. The ledger checks the batch when the request comes and again in the transaction that carries the approval out, and each of these has to hold both times:

| `unmet` | What has to hold |
| --- | --- |
| `OUTCOME_NOT_PROVEN` | The batch is closed as `MOVED`, `REFUSED`, `CANCELLED` or `NOT_SENT` by evidence the ledger took, or it is open and [a cancel is confirmed](#a-transfer-the-bank-never-proves-is-closed-as-cancelled) |
| `MOVEMENT_NOT_ON_THE_STATEMENT` | The movement of a `MOVED` batch is [matched](flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request) with one line of a statement. A line that the bank changed or withdrew after the match does not count, also when the bank gave it another request id |
| `RETURN_NOT_ON_THE_STATEMENT` | The same for the return, when the ledger booked one |
| `RETURN_NOT_PROVEN` | The hold that banking-service sent last says `NOTHING` as `sentBack`, or it says `AWAITS_RETURN` and the ledger booked the return. With `BEYOND_THE_RETURN` it does not hold whatever the ledger booked, and the order in which the hold and the return arrived changes nothing. Money that came back in part, twice, again after its return was booked or under a booking the bank corrected is still at JayPay, and a release would settle the batch as paid in full. No action finishes such a batch yet, see [the limits](limitations.md) |
| `STATEMENT_NOT_COMPLETE` | For a `REFUSED`, `CANCELLED` or `NOT_SENT` batch the newest statement of every day from the day of the grant, or the day the batch was made when it was not granted, through the second banking day after the later of the grant and the last hold was taken into the matching, because a statement that is not there cannot say that no money moved. `statementsThrough` names that last day |
| `BANK_HOLIDAYS_NOT_LISTED` | The [holidays of the banks](runbooks/bank-holidays.md) are listed for every year that this second banking day needs. Without the list the day is unknown and the batch stays held until a release lists the year |
| `REQUEST_ON_THE_STATEMENT` | For a `REFUSED`, `CANCELLED` or `NOT_SENT` batch no line and no match of a statement names the request of the batch or the bank number of its evidence, under whatever request id |
| `PAYMENTS_STOPPED` | No [work on the payments](flow-states.md#the-work-on-the-payments-of-a-batch) is stopped and no hold for `PAYOUTS_DO_NOT_MATCH` is open. A [check](#post-ledgerpayout-progressbatchesbatchidrecheck) ends that one |

When one does not hold at the request, it answers 409 `PAYOUT_HOLD_NOT_RELEASABLE` with the codes in `unmet` and with `statementsThrough` as the batch has it, and keeps nothing. When one does not hold at the approval, or a hold with a number above `throughHold` came meanwhile, the approval ends as `OVERTAKEN` with the reason, the holds stay and a new request is needed. An approval the requester sends is refused with 403 `APPROVAL_OF_OWN_REQUEST`.

A release ends every open hold up to `throughHold` in one transaction: each keeps its row with `endedBecause` `RELEASED` and the approval. The amount of the batch leaves what is unresolved, and the merchant stops waiting as `HELD_BY_EVIDENCE` unless another batch of it is held. No money is sent and no entry is written. payment-service settles what is left of the batch in its next run, and the merchant gets the ordinary batch of the next payout day. Evidence that comes later and contradicts the batch again is a new hold with the next number.

#### A transfer the bank never proves is closed as cancelled

An open batch is held and takes no refusal and no cancellation, so a transfer whose outcome the bank never proves would wait for ever. The same request closes such a batch as `CANCELLED`, and the answer of the batch says so before anybody asks, in `release.closesAs`. The owner decided the four things it takes:

| What has to hold | How the ledger knows |
| --- | --- |
| The bank was asked to cancel under the key of the batch and answered for certain that it cancelled or does not pay. No answer and a key the bank does not know are not enough | The hold of banking-service with the highest number carries `cancelledNumber`. banking-service sets it by [its own rules](#post-bankingpayout-batchesbatchidcancel-requests) and takes it away with the next hold when the records change. No open hold of the batch may say a movement or a return, and the number may not be that of other evidence. Otherwise `OUTCOME_NOT_PROVEN` |
| Every statement from the last attempt to send through the second banking day after it is there, and none has a line of the transfer | `STATEMENT_NOT_COMPLETE`, `BANK_HOLIDAYS_NOT_LISTED` and `REQUEST_ON_THE_STATEMENT`, as for a batch that is closed as cancelled, with the number of the cancel as the bank number. The window is from the day of the grant through the second banking day after the later of the grant and the last hold, and the hold of the cancel comes after the last attempt |
| The key can never be sent again | It already cannot: the ledger grants a held or closed batch for an inquiry only, and banking-service sends a key only while nothing shows that it reached the bank, which a cancel is not accepted for |
| One person asks and another approves, whatever the amount | The approval `PAYOUT_HOLD_RELEASE`, with `detail.closesAs` `CANCELLED` |

The approval is carried out in one transaction. The ledger checks all of it again, takes the cancellation with `cancelledNumber` as its bank number in the way it takes one that banking-service proves, and ends the holds. So the batch, its usage, the work that releases its payments and the wait of its merchant end as for every cancelled batch, and the payments are in the batch of the next payout day. A batch that was closed between the request and the approval, by a movement the bank proved, overtakes the approval with `PAYOUT_BATCH_CLOSED_MEANWHILE`. A transfer that shows up afterwards, on a statement or in an answer of the bank, is a contradiction of a closed batch and holds it again under the next number, and its merchant gets no further batch.

It needs `reasonCode`, `reason` and `requestKey` as the [check](#post-ledgerpayout-progressbatchesbatchidrecheck) does, and answers 202 with the request that was kept and the batch. The same `requestKey` with the same reason, reference and staff member answers the request that was kept. With anything else it answers 409 `REQUEST_KEY_REUSED`. 409 `APPROVAL_ALREADY_OPEN` says that a request for this batch waits already, 409 `PAYOUT_BATCH_NOT_HELD` that no hold for what the bank said is open, 403 `STAFF_NOT_NAMED` that the caller names no staff member, and 404 `PAYOUT_BATCH_NOT_FOUND` that no batch has the id. 503 `PAYOUT_HOLD_RELEASE_NOT_KEPT` says that the outcome is not known: send the same body again.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `batchId` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `batch` | `object` |
| `batch.amount` | `int64` |
| `batch.batchId` | `string` |
| `batch.closedAs` | `one of MOVED, REFUSED, CANCELLED` |
| `batch.closedAt` | `instant, null` |
| `batch.currency` | `string` |
| `batch.draft` | `object` |
| `batch.draft.amount` | `int64` |
| `batch.draft.droppedAt` | `instant, null` |
| `batch.draft.droppedBecause` | `string, null` |
| `batch.draft.emptiedAt` | `instant, null` |
| `batch.draft.payments` | `int64` |
| `batch.draft.queuedAt` | `instant` |
| `batch.draft.sealedAt` | `instant, null` |
| `batch.draft.servedAt` | `instant` |
| `batch.draft.stoppedAt` | `instant, null` |
| `batch.draft.stoppedAtPayment` | `string, null` |
| `batch.draft.stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `batch.grantedAt` | `instant, null` |
| `batch.held` | `object, null` |
| `batch.held.number` | `int64` |
| `batch.held.reason` | `one of TOLD_BY_BANKING, ANOTHER_OUTCOME, NUMBER_OF_ANOTHER_EVIDENCE, PAYOUTS_DO_NOT_MATCH` |
| `batch.held.since` | `instant` |
| `batch.held.toldKind` | `string, null` |
| `batch.held.toldNumber` | `string, null` |
| `batch.madeAt` | `instant, null` |
| `batch.merchantId` | `string` |
| `batch.merchantWaitsFor` | `string, null` |
| `batch.ofTheAccount` | `boolean, null` |
| `batch.payments` | `int64` |
| `batch.payoutDay` | `date` |
| `batch.returnNumber` | `string, null` |
| `batch.returnedAt` | `instant, null` |
| `batch.since` | `instant` |
| `batch.stage` | `one of HELD, DRAFT_STOPPED, DRAFT_DROPPED, DRAFT_FILLING, MADE, AT_THE_BANK, CONFIRMING, CONFIRMED, REFUSED, CANCELLED, NOT_SENT, RETURNED` |
| `batch.stuck` | `boolean` |
| `batch.takenAgain` | `boolean` |
| `batch.transactionNumber` | `string, null` |
| `batch.work` | `list of object` |
| `batch.work[].amount` | `int64` |
| `batch.work[].doneAt` | `instant, null` |
| `batch.work[].kind` | `one of CONFIRMATION, REVERSAL, RELEASE` |
| `batch.work[].payments` | `int64` |
| `batch.work[].queuedAt` | `instant` |
| `batch.work[].servedAt` | `instant` |
| `batch.work[].state` | `one of WAITING, DONE, STOPPED` |
| `batch.work[].stoppedAt` | `instant, null` |
| `batch.work[].stoppedAtPayment` | `string, null` |
| `batch.work[].stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `release` | `object` |
| `release.approvalId` | `int64` |
| `release.askedAt` | `instant` |
| `release.releaseId` | `int64` |
| `release.requestKey` | `string` |
| `release.throughHold` | `int64` |

### POST `/ledger/payout-progress/batches/{batchId}/recheck`

`POST /ledger/payout-progress/batches/{batchId}/recheck` has the job look again at the payments of a batch or a draft that stopped, from the first one. An operator may send it through the gateway, and one person is enough, because the person decides nothing about the money. The Payout batches page of the admin console sends it. What is stopped is the [draft](flow-states.md#the-draft-of-a-batch) or one [work on the payments](flow-states.md#the-work-on-the-payments-of-a-batch), never two at once, so the request does not name it and `kind` of the answer does.

The count and the sum begin at zero and have to be those of the batch at the end. A payment that is written already is only compared, so none is written twice. When all are as recorded, the work is done, and the hold that this stop made, `PAYOUTS_DO_NOT_MATCH`, ends in the same transaction. No hold with another `reason` ends. When one still differs, the work stops there again and the hold stays. Until then the batch stays held: its amount is unresolved, its merchant gets no other batch and payment-service settles none of its payments. A draft that is checked again is judged at its end as any other, so it is dropped when its day passed or something else changed. The job does not run while it is paused.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `PAYOUT_BATCH_NOT_FOUND`. The same `requestKey` with the same reason, reference and staff member answers the check that was kept and starts nothing. With anything else it answers 409 `REQUEST_KEY_REUSED`. When nothing is stopped, because it goes on, is done or another person asked first, it answers 409 `PAYOUT_BATCH_NOT_STOPPED`. 503 `PAYOUT_RECHECK_NOT_KEPT` says that the outcome is not known: send the same body again. The answer is the check and the batch as [`GET /ledger/payout-progress/batches/{batchId}`](#get-ledgerpayout-progressbatchesbatchid) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `batchId` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `batch` | `object` |
| `batch.amount` | `int64` |
| `batch.batchId` | `string` |
| `batch.closedAs` | `one of MOVED, REFUSED, CANCELLED` |
| `batch.closedAt` | `instant, null` |
| `batch.currency` | `string` |
| `batch.draft` | `object` |
| `batch.draft.amount` | `int64` |
| `batch.draft.droppedAt` | `instant, null` |
| `batch.draft.droppedBecause` | `string, null` |
| `batch.draft.emptiedAt` | `instant, null` |
| `batch.draft.payments` | `int64` |
| `batch.draft.queuedAt` | `instant` |
| `batch.draft.sealedAt` | `instant, null` |
| `batch.draft.servedAt` | `instant` |
| `batch.draft.stoppedAt` | `instant, null` |
| `batch.draft.stoppedAtPayment` | `string, null` |
| `batch.draft.stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `batch.grantedAt` | `instant, null` |
| `batch.held` | `object, null` |
| `batch.held.number` | `int64` |
| `batch.held.reason` | `one of TOLD_BY_BANKING, ANOTHER_OUTCOME, NUMBER_OF_ANOTHER_EVIDENCE, PAYOUTS_DO_NOT_MATCH` |
| `batch.held.since` | `instant` |
| `batch.held.toldKind` | `string, null` |
| `batch.held.toldNumber` | `string, null` |
| `batch.madeAt` | `instant, null` |
| `batch.merchantId` | `string` |
| `batch.merchantWaitsFor` | `string, null` |
| `batch.ofTheAccount` | `boolean, null` |
| `batch.payments` | `int64` |
| `batch.payoutDay` | `date` |
| `batch.returnNumber` | `string, null` |
| `batch.returnedAt` | `instant, null` |
| `batch.since` | `instant` |
| `batch.stage` | `one of HELD, DRAFT_STOPPED, DRAFT_DROPPED, DRAFT_FILLING, MADE, AT_THE_BANK, CONFIRMING, CONFIRMED, REFUSED, CANCELLED, NOT_SENT, RETURNED` |
| `batch.stuck` | `boolean` |
| `batch.takenAgain` | `boolean` |
| `batch.transactionNumber` | `string, null` |
| `batch.work` | `list of object` |
| `batch.work[].amount` | `int64` |
| `batch.work[].doneAt` | `instant, null` |
| `batch.work[].kind` | `one of CONFIRMATION, REVERSAL, RELEASE` |
| `batch.work[].payments` | `int64` |
| `batch.work[].queuedAt` | `instant` |
| `batch.work[].servedAt` | `instant` |
| `batch.work[].state` | `one of WAITING, DONE, STOPPED` |
| `batch.work[].stoppedAt` | `instant, null` |
| `batch.work[].stoppedAtPayment` | `string, null` |
| `batch.work[].stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |
| `recheck` | `object` |
| `recheck.amount` | `int64` |
| `recheck.askedAt` | `instant` |
| `recheck.kind` | `one of DRAFT, CONFIRMATION, REVERSAL, RELEASE` |
| `recheck.payments` | `int64` |
| `recheck.reason` | `string` |
| `recheck.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `recheck.recheckId` | `int64` |
| `recheck.reference` | `string, null` |
| `recheck.requestKey` | `string` |
| `recheck.staff` | `string, null` |
| `recheck.stoppedAt` | `instant` |
| `recheck.stoppedAtPayment` | `string, null` |
| `recheck.stoppedBecause` | `one of PAYMENT_DIFFERS, TOTAL_DIFFERS` |

### GET `/ledger/payout-batches/{batchId}`

Reads a batch and its payments, by payment number. `after` takes the last number of the page before, and `limit` 1 through 1000, 1000 when it is left out. The answer has `batch`, `payments`, each with `paymentId` and `sent`, and `next`, the `after` of the next page or null. payment-service reads here how a batch ended.

`batch.work` has one element for each [work on the payments](flow-states.md#the-work-on-the-payments-of-a-batch): `kind`, `state` as `WAITING`, `DONE` or `STOPPED`, `payments` and `amount` as far as it got, of the `payments` and `amount` of the batch, `queuedAt`, `servedAt`, `doneAt`, `stoppedAt`, `stoppedBecause` and `stoppedAtPayment`. A payout reached the merchant and is confirmed in full when `state` is `MOVED`, `held` and `returnNumber` are null and the work `CONFIRMATION` is `DONE`. `batch.waitsFor` names the batch of the merchant whose work keeps an open batch from its first grant, or is null. An unknown batch gives 404, and so does a draft.

### POST `/ledger/payouts`

`POST /ledger/payouts` records a payout in the ledger. Only payment-service calls it.

`POST /ledger/payouts` takes `{"paymentId":"<payment number>","debitRequestId":"<request id of the debit>","merchantId":"<member number>","amount":<payout>,"fee":<fee>}` and records the payout once. `fee` may be left out or null, and is then not compared. The fee is not part of what makes the same payout, because a refund before the payout lowers what payment-service keeps of it: a repeat with another fee answers as the first payout did, and the fee the payout was checked against is kept as `checked`, see [`GET /ledger/commands/{scope}/{businessId}`](#get-ledgercommandsscopebusinessid). A fee that is not a whole number from 0 to 10000000 answers 400 `INVALID_FEE`. The payout is recorded only when the entry under `debitRequestId` is the debit of a payment, which debits a wallet and credits the payables of a merchant or the fee revenue, that credits the payables of this merchant by `amount` and the fee revenue by `fee`, so a payout never takes the payables below zero and never pays a payment the ledger does not hold. Otherwise it answers 409 and writes nothing: `PAYMENT_DEBIT_NOT_IN_LEDGER` when the ledger holds no such debit, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT` when the debit credited only the payables of another merchant, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` when it credited the payables of this merchant by another amount, and `PAYMENT_DEBIT_OF_ANOTHER_FEE` when it credited the fee revenue by another fee. Each refusal is logged at `INFO` with the payment, the debit and the merchant. A payout that is already recorded is answered before the debit is read, so one recorded with an opening entry before 0.15.0 is still repeated and confirmed. The same payment sent again answers the same and writes nothing, and the same payment with another merchant or amount answers 409 with `{"error":"PAYOUT_RECORDED_OTHERWISE"}`. A bad payment id answers 400 `INVALID_PAYMENT_ID`, and a bad `debitRequestId` answers 400 `INVALID_REQUEST_ID`. A `paymentId` or a `merchantId` written with a leading zero, or past the largest number of 63 bits, is a bad one, 400 `INVALID_PAYMENT_ID` and 400 `INVALID_MEMBERSHIP_ID`, so one payment has one entry key. An optional `offset`, a whole number from 0 to `amount`, keeps that much of the payout back for what the merchant owes for refunds after its payouts: the payables go down by `amount`, `MERCHANT_RECEIVABLES:<merchantId>` by `offset` and the bank transfer clearing takes only `amount - offset`, the amount sent, a line of 0 left out. Another offset answers 400 `INVALID_OFFSET`, and an offset over what the merchant owes answers 409 `OFFSET_OVER_THE_RECEIVABLE`, checked under a lock of the receivable of the merchant. A payout that would leave the merchant owed less than its open holds set aside answers 409 `MERCHANT_MONEY_HELD` and records nothing, and the same payout is recorded once the hold is released or expires. A payout that sends 0 is confirmed without a line, see decision [0072](decisions/archive/0.15.0/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md). A payout that is not recorded yet reads the control row of the payouts before it locks the debit: it answers 409 `PAYOUTS_BLOCKED` and records nothing while a block of every payout or of its merchant is open or the control is not enforced, see [`GET /ledger/payout-control`](#get-ledgerpayout-control), and 503 `PAYOUT_CONTROL_NOT_READ` when the row is missing or is not given within 2 seconds, after which the same request is sent again. A payout that is recorded is answered as before under a block, because the answer is a fact of the ledger and permits no transfer, see decision 0174. The payout is recorded together with one row of `payout_obligation`, money migration `0053`, unique by the payment and by the debit, so one payment and one debit back one payout: a payout under a debit that already backs the payout of another payment answers 409 `PAYOUT_RECORDED_OTHERWISE`. The order of a new payout is the shared lock of the control row, the lock of the debit, a second read of what is recorded in a statement after that lock, the blocks, the debit less its refunds before the payout, the offset, and what the merchant is owed. A debit the ledger holds no wallet change under is not locked and answers 409 `PAYMENT_DEBIT_NOT_IN_LEDGER`. An `amount` that the debit backed before a refund that is recorded now, more than what is owed now and at most what the debit credited, answers 409 `PAYOUT_QUOTE_STALE`, also when the refunds took all of it, and every other amount answers `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` as before. The balance row of the payables of the merchant in KRW is locked and must hold `booked - reserved` of at least `amount`, whether or not a hold is open: a row that is missing or whose `booked` is less than `amount` answers 409 `PAYABLE_SHORT`, and one whose `booked` covers `amount` and whose `reserved` takes it below answers `MERCHANT_MONEY_HELD`. The answer says what the ledger holds: `recorded` is `NOW` when this request recorded the payout and `BEFORE` when it was recorded already, with `debitRequestId`, `entryKey`, `currency`, `owed`, `offset`, `sent`, which is `owed - offset`, and `controlRevision`, the revision of the control row the payout was recorded under, null for a payout from before the control enforced. `amount` repeats `owed` for a caller of the release before. Neither `NOW` nor `BEFORE` permits a transfer. A payout recorded before the obligations, by the release before or with an opening entry, is answered `BEFORE` by its entry. It gets its obligation when it is asked again only where the ledger names the debit, which is when the command kept for the payout was recorded with this `debitRequestId` or the debit is `payment-<paymentId>-decrease`, and that debit backs the payout. Until then the answer has `debitRequestId` null, because the ledger does not prove the debit, and the other fields are those of the entry. A new payout under the debit `payment-<n>-decrease` of another payment `n` whose payout is recorded answers 409 `PAYOUT_RECORDED_OTHERWISE`, also while that payout has no obligation yet. money-service also looks at such payouts by itself every minute, under the debit `payment-<paymentId>-decrease`: one the ledger proves gets an obligation with the provenance `VERIFIED_LEGACY`, and one it does not is kept in `payout_obligation_unproven` with the reason and logged at `WARN`, and changes nothing else. A request and the worker prove a payout by the same rule. A payout of an earlier release that is asked again under a debit the ledger names, where that debit backs the obligation of another payment or is the debit `payment-<n>-decrease` of another payment whose payout is recorded, answers 409 `PAYOUT_RECORDED_OTHERWISE` and is kept there with `DEBIT_OF_ANOTHER_OBLIGATION`, so payment-service sends nothing new for it and a person looks. One that is not proved for another reason is kept there with that reason and answered `BEFORE` with `debitRequestId` null. An entry key `payout:<n>` whose `n` is written with a leading zero or a sign is no payment and is kept with `KEY_NOT_OF_A_PAYMENT`. One the worker could not read is logged at `WARN` with its `entry_key`, and the round goes on with the next.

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
| `controlIncarnation` | `string` (optional UUID for a verified direct payment-service caller on a live obligation) |
| `controlRevision` | `int64` |
| `currency` | `string` |
| `debitRequestId` | `string` |
| `entryKey` | `string` |
| `merchantId` | `string` |
| `offset` | `int64` |
| `owed` | `int64` |
| `paymentId` | `string` |
| `recorded` | `string` |
| `sent` | `int64` |

### POST `/ledger/payouts/confirm`

`POST /ledger/payouts/confirm` moves a payout the bank confirmed to the bank. Only payment-service calls it.

`POST /ledger/payouts/confirm` takes `{"paymentId":"<payment number>"}` and moves the payout from the bank transfer clearing to the bank once, answering with the request. A payout that was not recorded answers 409 `PAYOUT_NOT_RECORDED` and writes nothing. A payout recorded before the clearing accounts already credited the bank, so it moves nothing.

If the ledger holds a payout reservation or a committed evidence hold for this payment, the endpoint answers 409 `PAYOUT_EVIDENCE_REQUIRED` and writes no confirmation. Review the ledger record and verified bank evidence. The same request continues to return 409 while the reservation or hold exists.

The isolated evidence hold takes effect at the ledger commit. Case intake in banking-service alone does not change the endpoint response. If a legacy confirmation committed first without a reservation, the ledger refuses the later hold and the same confirmation request replays its success without another posting. Only upgraded writers share this lock. Keep dispatch disabled and limits at zero until older writers are fenced and activation is approved.

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |

### POST `/ledger/payouts/cancellations`

Only a verified direct banking-service caller can present a final cancellation or a final refusal of the bank. The route is internal and registered only with `MONEY_PAYOUT_DISPATCH_GRANTS=true`. It records evidence that the bank moved nothing and will move nothing under the key. It cannot order a bank to cancel or send money.

Use the [dispatch grant fields](#post-ledgerpayoutsdispatch-grants) except `callId`. Include `transactionNumber` as a positive canonical decimal string and `outcome` as `CANCELLED` or `REFUSED`. The original control incarnation, both revisions, payment, attempt, merchant, account, net amount and currency must match. The body must fit in 4096 bytes. The ledger checks both outcomes the same way and keeps the outcome with the closing in `payout_cancellation.outcome`. It does not read the stop, so a reservation closes during one. See [0284](decisions/0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md).

An empty 200 acknowledges a verified closing or its exact repeat, with the same number, revision and outcome, in the absence of a conflict. A missing direct identity gives 403 at the handler. Authentication can reject a request earlier. Malformed input gives 400, conflicting evidence or a missing reservation gives 409 and unavailable storage gives 503. Retry an unanswered request with the same terms and number. On conflict keep the payment under review and deliver an [evidence hold](#post-ledgerpayoutsevidence-holds).

### POST `/ledger/payouts/dispatch-grants`

The dispatch grant route accepts only a verified direct banking-service request to money-service. It is registered only with `MONEY_PAYOUT_DISPATCH_GRANTS=true`.

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |
| `merchantId` | `string` |
| `accountId` | `string` |
| `attemptKey` | `string` |
| `amount` | `integer` |
| `currency` | `string` |
| `controlIncarnation` | `string` |
| `controlRevision` | `integer` |
| `obligationRevision` | `integer` |
| `callId` | `string` |

Use positive canonical decimal IDs, the original attempt key, the positive net payout in KRW, the control incarnation and revision of the preparation that asks and the obligation revision stored with the attempt. The control incarnation is a canonical UUID. Both revisions are positive and the obligation revision is at most the control revision. Banking generates a fresh canonical version 4 UUID for each HTTP call.

A 200 JSON reply carries `callId`, `attemptKey` and `decision`. The grant that commits the reservation returns `GRANTED_NOW`. The ledger reads the stop, the deciding run and the control values of the request before it looks for a reservation. An exact repeat for an open reservation, one with no receipt, cancellation, return or hold, returns `GRANTED_NOW` again without another charge when the request names the current control incarnation and revision and a new payout would pass. Under a stop, a deciding run, an older revision or another incarnation the repeat gives 409. An exact repeat for a closed reservation returns `INQUIRE_ONLY`. A reply with `GRANTED_NOW` also carries `controlRevision`, the positive control revision stored with the reservation. Banking checks both reply identifiers before using the decision and refuses a `controlRevision` that is not an integer from the obligation revision through the control revision of the request. An unanswered or unusable reply permits inquiry only. So does a `GRANTED_NOW` without `controlRevision`, which the ledger of 0.22.0 gives: banking does not send under a reservation whose revision it does not know, because the cancellation of that payout would name another revision and the ledger would refuse it. Banking-service of 0.22.0 cannot read `controlRevision` and treats such a reply as inquiry only.

Once [the single grant is closed](flow-states.md#the-closure-of-the-single-grant), no request commits a reservation: a request without one answers 409, and an exact repeat for a reservation of before answers `INQUIRE_ONLY` whether it is open or not.

banking-service no longer calls this route and the routes that take the evidence of one payment: it sends [batches](#post-bankingpayout-batchesprepare). See [0272](decisions/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md).

A refusal gives 409, malformed input gives 400 and storage failure gives 503. A missing verified direct peer gives 403 at the handler. Authentication can reject the request earlier. See the commit and recovery rules in [0206](decisions/archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md).

### POST `/ledger/payouts/evidence-holds`

Only a verified direct request from banking-service can report conflicting evidence for an existing payout reservation. This route has no gateway mapping.

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |
| `merchantId` | `string` |
| `accountId` | `string` |
| `attemptKey` | `string` |
| `amount` | `integer` |
| `currency` | `string` |

Use the three positive canonical decimal IDs, original attempt key, positive net amount and KRW currency of the reservation. Send no transaction number or outcome. A hold can precede proof of movement. The ledger checks the destination and live obligation under the same locks as confirmation. The hold blocks later confirmation and preserves any existing posting.

An empty 200 acknowledges the hold or an exact repeat. A missing or mismatched reservation or conflicting identity gives 409. A malformed request gives 400. The handler returns 403 without a verified peer. Authentication can reject the request earlier. Storage failure gives 503. Retry only the hold after a lost response. Acknowledgement leaves the conflict open. See [0226](decisions/archive/0.22.0/0226-banking-reports-conflicting-payout-evidence-to-the-ledger.md) for the effect on capacity.

### POST `/ledger/payouts/movements`

Only banking-service may submit a verified payout movement directly to money-service. A gateway call, a declared service name or a payment number alone cannot confirm it. This internal route has no public gateway mapping. Receipt delivery is disabled in all environments. A receipt cannot initiate a bank transfer.

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |
| `merchantId` | `string` |
| `accountId` | `string` |
| `transactionNumber` | `string` |
| `attemptKey` | `string` |
| `amount` | `integer` |
| `currency` | `string` |
| `outcome` | `string` |

The four IDs and numbers are positive canonical decimal strings. The account is the registered destination. The attempt key identifies the original reservation. The amount is the positive net payout in KRW. Only `LANDED` qualifies. The ledger checks the obligation, destination, reservation and posting under the budget and obligation locks. It records the bank transaction, balanced entry and confirmation command together.

An exact repeat of a confirmed, unheld movement also returns 200. A conflict, missing reservation, hold, cancellation or return gives 409. A malformed request gives 400. A missing direct peer gives 403 at the handler. Authentication can reject the request earlier. Storage failure gives 503. An unanswered request remains unresolved. Retry the same evidence only. If a hold or return intervenes after a lost reply, a retry can give 409 even after a successful commit. Check the original movement and refer unresolved evidence for review. Never infer a failed transfer or resend money from this response. This route cannot grant permission to send or raise a limit.

### POST `/ledger/payouts/outcome`

Only a verified direct payment-service request can read this internal route. It is registered with `MONEY_PAYOUT_DISPATCH_GRANTS=true`. The body contains only `paymentId`, a positive canonical decimal string. The query makes no change and grants no permission to send money.

A 200 returns the [movement fields](#post-ledgerpayoutsmovements) with `outcome` set to `CONFIRMED` or `RETURNED`, plus the original `controlIncarnation` (UUID string) and `obligationRevision` (positive integer). Only a return includes `returnNumber`, a positive decimal string distinct from the original transaction number. The ledger must verify the original posting and its full reversal together for a return.

A reservation that [closed without a movement](#post-ledgerpayoutscancellations) answers 200 with the same fields and `outcome` set to `REFUSED` or `CANCELLED`. Its `transactionNumber` is the number of the bank that the closing names, and it has no `returnNumber`. The ledger answers so only while the verified revision of the closing is that of the reservation and no hold, movement, return or confirmation exists. A caller that does not know the two outcomes takes them as no outcome.

Missing or conflicting proof, a closing beside a movement or a hold gives 409. Malformed input gives 400, an unverified peer gives 403 at the handler and unavailable storage gives 503. A timeout leaves the payment unchanged. Repeat the read with the same payment number. No service calls this route: payment-service reads a [batch](#get-ledgerpayout-batchesbatchid), and 0.22.0 calls neither.

### POST `/ledger/payouts/returns`

With `MONEY_PAYOUT_DISPATCH_GRANTS=true`, verified banking-service may submit the [movement fields](#post-ledgerpayoutsmovements) with outcome `RETURNED`, the original transaction number and a distinct `returnNumber` as a positive canonical decimal string. Only the full amount of a confirmed movement qualifies. One reversal and an exact repeat give an empty 200. Conflicting or unconfirmed evidence gives 409. Invalid input gives 400, an unverified peer gives 403 and unavailable storage gives 503. A lost reply permits a retry of the same proof only.

### POST `/ledger/payouts/single-grant-closure`

`POST /ledger/payouts/single-grant-closure` closes [the single grant](flow-states.md#the-closure-of-the-single-grant) for good, and only while the staff stopped every payout, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). Only payment-service with a proven identity sends it, as the first step of [the closure of the old payouts](#post-paymentold-payoutsclosure). Every other caller gets 403, and the gateway does not route it. It answers whether `MONEY_PAYOUT_DISPATCH_GRANTS` is on or off.

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `staff` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- The fields are as for [the closure at the bank](#post-bankingold-payout-senderclosure). Anything else is 400 without a body, and nothing changed.
- 200 with `decision` `REFUSED` and `reason` `PAYOUTS_NOT_STOPPED`, and nothing changed, while no block of the staff on every payout is open. A block of one merchant and a block the ledger opened itself are no stop here, because the ledger lifts its own block by itself.
- The stop is read under the lock a lift of it needs. A lift that starts while the closure runs waits until the row is committed, and a closure that waited for a lift reads no stop and writes nothing.
- 200 with `decision` `CLOSED` and the values of the row once the row is there. The first request writes it. Every later request writes nothing and is answered with the row of the first, also when another staff member sends it with another reason and when the stop was lifted meanwhile.
- 503 when the control row of the payouts was not given in time or the database failed. Nothing changed, and the same request can be sent again.

Response body: `object`

| Field | Type |
| --- | --- |
| `closedAt` | `instant` |
| `reasonCode` | `string` |
| `reference` | `string or null` |
| `service` | `string` |
| `staff` | `string` |
| `decision` | `string` |
| `reason` | `string` |

### POST `/ledger/refund-decisions`

`POST /ledger/refund-decisions` records the refund of a payment, from the merchant and the fee revenue to the wallet of the payer, on the side of its payout that the ledger decides. Only payment-service calls it, for every refund.

`POST /ledger/refund-decisions` takes `{"paymentId":"<payment number>","refundId":"<refund number>","debitRequestId":"<request id of the debit>","payerId":"<member number>","merchantId":"<member number>","amount":<amount>,"fee":<fee given back>,"afterPayout":<the side the caller expected>}` and records one entry under the key `refund:<paymentId>:<refundId>`: the payables of the merchant down by `amount - fee`, the fee revenue down by `fee`, and the wallet of the payer up by `amount`, a line of 0 left out. A row of `payment_refund` keeps the fields. It checks the refund against the debit under `debitRequestId` less the refunds of the payment before it, and otherwise answers 409 and writes nothing: `MERCHANT_MONEY_HELD` when the refund would leave the merchant owed less than its open holds set aside, which is not kept as a final refusal, `PAYMENT_REFUNDED_OTHERWISE` when `/money/refund` gave the debit back whole, `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_PAYER`, `REFUND_OVER_THE_PAYMENT` and `REFUND_OVER_THE_FEE`. It does not ask membership-service about the payer: money that comes back is taken whatever the state of the member, see decision [0277](decisions/0277-the-ledger-takes-money-that-comes-back-whatever-the-state-of-the-member.md). The same refund sent again answers the same, `paymentId`, `refundId`, `entryKey`, `amount`, `fee` and `afterPayout`, and writes nothing, and with other fields 409 `REFUND_RECORDED_OTHERWISE`. A bad `refundId` answers 400 `INVALID_REFUND_ID`, and a fee that is not a whole number from 0 to the amount 400 `INVALID_FEE`. A payout recorded after refunds carries only what is left of the payables of the payment. See decisions [0070](decisions/archive/0.15.0/0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md) and [0072](decisions/archive/0.15.0/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md).

money-service decides whether the refund comes before or after the payout of its payment, under the lock of the debit that every payout and refund of the payment takes, and the answer carries the decision as `afterPayout`. A refund is after the payout when the payout of the payment is recorded with an obligation for that debit and merchant, and before it when no payout of the payment is recorded. A refund after the payout debits `MERCHANT_RECEIVABLES:<merchantId>` by `amount - fee` instead of the payables. `afterPayout` of the request is what payment-service expected and decides nothing: `payment_refund.after_payout` keeps the decision, `payment_refund.asked_after_payout` what was asked, and `jaypay_refund_lines_asked_otherwise` counts the refunds where the two differ. A repeat is answered with the decision that was kept, whatever it asks. That also holds for a refund that money-service 0.21.x recorded on the side its caller chose: its row has no `asked_after_payout`, and it is answered with the side it was recorded on. A payout recorded before `payout_obligation` existed is proved by the rule of `POST /ledger/payouts` first, and when it is not proved, or the debit backs the payout of another payment or another obligation, the refund is not recorded on either side: the request answers 500, a row of `refund_line_unproven` keeps the refund, its payment and the reason until the refund is recorded or refused for good, `jaypay_refund_lines_unproven` counts the rows, and payment-service keeps the refund `REQUESTED`. The checks of the refund against its debit come before the decision, so a refund that names another merchant or payer is a 409 and writes no row.

Until 0.21.x a caller chose the side on `POST /ledger/refunds`. 0.22.0 does not have that route and answers 404 there with an empty body, and nothing is written, decision [0237](decisions/archive/0.22.0/0237-money-service-drops-the-route-on-which-a-caller-chose-the-side-of-a-refund.md). A money-service before 0.21.0 does not have this route and answers 404, which payment-service takes as no answer and never as a reason to ask with the side it chose, see decision [0177](decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md).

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
| `afterPayout` | `boolean` |
| `amount` | `int64` |
| `entryKey` | `string` |
| `fee` | `int64` |
| `paymentId` | `string` |
| `refundId` | `string` |

### POST `/ledger/refund-records`

`POST /ledger/refund-records` answers, for each refund named in `refunds`, what the ledger recorded of it: its row of `payment_refund`, its command, its entry and the event of the payer's wallet, all under the key `refund:<paymentId>:<refundId>`. For each payment of these refunds it answers what its refunds add up to. It is a question and changes nothing: the refunds are in the body because 200 of them do not fit a path. All of it is read in one transaction that sees one state of the ledger, taken at `readAt`, and `watermark` is the oldest transaction that was still running then. The gateway does not route it, and only payment-service may ask: any other caller gets 403 `PAYMENTS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The [check of the payments against the ledger](flow-states.md#check-of-the-payments-against-the-ledger) asks it. `refunds` that is missing, empty, longer than 200, names a refund twice or holds a number that is not text of digits without a leading zero answers 400 `INVALID_REFUNDS`.

`refunds` of the answer has one item for each refund, ordered by the number of the payment and then of the refund and not as in the question. Its `records` is:

- `NOTHING` when the ledger has no record of the refund. A refund the ledger refused, or did not record because it could not prove its side, leaves none, so it is not told apart from one that never arrived.
- `REFUNDED` when the row, the entry, the command and the event tell one refund. The lines of the entry have to be exactly those of the row: the wallet of the payer up by `amount`, the fee revenue down by `fee`, and what is left from the payables of the merchant, or from its receivables when `afterPayout` is true, a line of 0 left out. `afterPayout` is the side the ledger recorded and `askedAfterPayout` the one payment-service asked for, `null` for a refund on `POST /ledger/refunds`, which has no other side than the one it asked for.
- `DISAGREES` for anything else. `evidence` then holds what was read and `reason`, the first rule that did not hold, and the fields of the refund are `null`. In every other answer `evidence` is `null`. A later release may add a reason, so a caller takes one it does not know as a disagreement too.

Every record is required, however old the refund is, so one that a release recorded before it wrote commands disagrees, see the [limitations](limitations.md#money-service).

| `reason` | What did not hold |
| --- | --- |
| `ROW_OF_ANOTHER_REFUND` | The row under the key names another payment or refund, or the row of this refund is under another key |
| `NO_ENTRY` | There is a command or an event, and no entry |
| `NO_REFUND_ROW` | There is an entry and no row in `payment_refund` |
| `DEBIT_NOT_OF_THE_PAYMENT` | The row names another debit than `payment-<paymentId>-decrease` |
| `ENTRY_NOT_OF_THE_REFUND` | The lines are not those of the row, in KRW: one is missing, one is added, or one has another account, owner, side or amount |
| `NO_COMMAND` | The command `PAYMENT_REFUND` is missing |
| `COMMAND_OF_ANOTHER_RESULT` | The command does not say `RECORDED`, or names other entries than this one |
| `COMMAND_OF_OTHER_CONTENT` | The fingerprint of the command is not the one of this debit, payer, merchant, amount, fee and side |
| `NO_EVENT` | The wallet of the payer has no `wallet-refunded` event for the refund |
| `EVENT_NOT_OF_THE_REFUND` | The event tells another payer, debit, amount or refund |

`evidence` shows at most 4 lines of the entry and 4 entry keys of the command, each key cut at 255 characters, and `lineCount` and `entryKeyCount` tell how many there are.

`payments` of the answer has one item for each payment that `refunds` names, in the order of their numbers. `refundCount`, `amount` and `fee` are over every row of `payment_refund` with the debit of the payment, also the refunds that were not asked for, and a sum too large for its type is told as the largest number. They are the rows alone: a refund told as `NO_REFUND_ROW` is not in them, and one that disagrees for another reason is in them as its row says. `reversedWhole` is true when `POST /money/refund` gave the debit back whole, which is no refund of payment-service and is in none of the sums.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `refunds` | `list of object` | yes |
| `refunds[].paymentId` | `string` | yes |
| `refunds[].refundId` | `string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `payments` | `list of object` |
| `payments[].amount` | `int64` |
| `payments[].debitRequestId` | `string` |
| `payments[].fee` | `int64` |
| `payments[].paymentId` | `string` |
| `payments[].refundCount` | `int64` |
| `payments[].reversedWhole` | `boolean` |
| `readAt` | `instant` |
| `refunds` | `list of object` |
| `refunds[].afterPayout` | `boolean` |
| `refunds[].amount` | `int64` |
| `refunds[].askedAfterPayout` | `boolean` |
| `refunds[].currency` | `string` |
| `refunds[].debitRequestId` | `string` |
| `refunds[].entryKey` | `string` |
| `refunds[].evidence` | `object` |
| `refunds[].evidence.command` | `object` |
| `refunds[].evidence.command.caller` | `string` |
| `refunds[].evidence.command.entryKeyCount` | `int64` |
| `refunds[].evidence.command.entryKeys` | `list of string` |
| `refunds[].evidence.command.operation` | `string` |
| `refunds[].evidence.command.recordedAt` | `instant` |
| `refunds[].evidence.command.result` | `string` |
| `refunds[].evidence.command.scope` | `string` |
| `refunds[].evidence.entry` | `object` |
| `refunds[].evidence.entry.lineCount` | `int64` |
| `refunds[].evidence.entry.lines` | `list of object` |
| `refunds[].evidence.entry.lines[].accountOwner` | `string` |
| `refunds[].evidence.entry.lines[].accountType` | `string` |
| `refunds[].evidence.entry.lines[].amount` | `int64` |
| `refunds[].evidence.entry.lines[].currency` | `string` |
| `refunds[].evidence.entry.recordedAt` | `instant` |
| `refunds[].evidence.event` | `object` |
| `refunds[].evidence.event.amount` | `int64` |
| `refunds[].evidence.event.debitRequestId` | `string` |
| `refunds[].evidence.event.membershipId` | `string` |
| `refunds[].evidence.event.recordedAt` | `instant` |
| `refunds[].evidence.event.requestId` | `string` |
| `refunds[].evidence.reason` | `string` |
| `refunds[].evidence.refund` | `object` |
| `refunds[].evidence.refund.afterPayout` | `boolean` |
| `refunds[].evidence.refund.amount` | `int64` |
| `refunds[].evidence.refund.askedAfterPayout` | `boolean` |
| `refunds[].evidence.refund.debitRequestId` | `string` |
| `refunds[].evidence.refund.entryKey` | `string` |
| `refunds[].evidence.refund.fee` | `int64` |
| `refunds[].evidence.refund.merchantId` | `string` |
| `refunds[].evidence.refund.payerId` | `string` |
| `refunds[].evidence.refund.paymentId` | `string` |
| `refunds[].evidence.refund.recordedAt` | `instant` |
| `refunds[].evidence.refund.refundId` | `string` |
| `refunds[].fee` | `int64` |
| `refunds[].merchantId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `string` |
| `refunds[].records` | `one of NOTHING, REFUNDED, DISAGREES` |
| `refunds[].refundId` | `string` |
| `watermark` | `string` |

### POST `/ledger/refunds/void`

`POST /ledger/refunds/void` makes a refund of a payment void before the ledger recorded it, and says whether it could. Only payment-service calls it, before a staff member closes a refund.

`POST /ledger/refunds/void` takes `{"paymentId":"<payment number>","refundId":"<refund number>"}` and answers 200 with both and `outcome`. `VOIDED` means that the ledger has no entry `refund:<paymentId>:<refundId>` and never will: a command `PAYMENT_REFUND_VOID` in `ledger_command` keeps the void, and every later attempt of that refund, also one that was under way, answers 409 `REFUND_VOIDED` and records nothing. `RECORDED` means that the entry is there, and nothing changes. The void takes the lock of the debit of the payment that a refund takes, so of a refund and its void at the same time the first wins and the second sees it. Sent again it answers the same. A payment without a debit in the ledger answers 409 `PAYMENT_DEBIT_NOT_IN_LEDGER` and keeps no void. A bad id answers 400 `INVALID_PAYMENT_ID` or `INVALID_REFUND_ID`, a caller other than payment-service 403 `PAYMENTS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The gateway does not route it. See decision [0219](decisions/archive/0.22.0/0219-a-refund-is-closed-only-after-the-ledger-made-it-void.md).

Request body: `object`

| Field | Type |
| --- | --- |
| `paymentId` | `string` |
| `refundId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `outcome` | `string` |
| `paymentId` | `string` |
| `refundId` | `string` |

### POST `/ledger/remittance-entries-by-id`

`POST /ledger/remittance-entries-by-id` answers, for each remittance in `remittances`, the entries the ledger keeps under the keys of that remittance, each with its lines, and the bank claim of the remittance, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The [check of the remittances of remittance-service against the ledger](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger) calls it for the remittances it compares and for the ids of entries that name no remittance. It is a question and changes nothing: the ids are in the body because 200 of them do not fit a path. The gateway does not route it, and only remittance-service may ask: any other caller gets 403 `REMITTANCES_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`.

Each entry is found by its key, and `role` says which key it is:

| `role` | Key |
| --- | --- |
| `DEBIT` | `remittance-<id>-decrease` |
| `CREDIT` | `remittance-<id>-increase` |
| `REFUND` | `remittance-<id>-refund` |
| `CONFIRMED` | `confirmed:remittance-<id>-decrease` |
| `NOT_PAID` | `not-paid:remittance-<id>-decrease` |
| `RECOVERED` | `recovered:remittance-<id>-decrease` |
| `REFUND_BY_ANOTHER` | the request id of the wallet change that refunded `remittance-<id>-decrease`, when it is none of the six keys above |

The ledger finds the refund under another request id itself: it looks for the wallet change that refunded `remittance-<id>-decrease`, of which there is one at most, and answers the entry under the request id of that change as `REFUND_BY_ANOTHER`, with the debit it refunded in `refunds`. Only an entry with that role has `refunds`, and it is never `null`. So a debit that was refunded under another request id is seen whatever remittance-service knows of it, also when the remittance was credited to its receiver. A remittance has each entry once: when the request id of the refund is one of the six keys, the entry is answered with the role of that key alone, and the usual refund under `remittance-<id>-refund` is `REFUND`. An entry with the role `REFUND` is answered as it is kept, and the ledger does not tell here whether a wallet change under that key refunded the debit. A refund without an entry in the journal is not answered. The refunds of a payment, which give back a part of a debit, are not looked for, because the ledger refuses one against a debit that credits no merchant and no fee.

The answer holds one object for each id in `remittances`, in the order they were sent. `entries` is in the order of the table above and is empty when the ledger has none of the keys. `lines` holds the first four lines of an entry in the order they were posted, and `lineCount` is how many lines the entry has, so that a fifth line is seen. The owner of a `BANK` line is the empty string. `bankClaim` is the claim on the bank that a refund ahead of the bank opened for `remittance-<id>-decrease`, with its `status`, one of `OPEN`, `SETTLED`, `RECOVERABLE` and `RECOVERED`, the `refundRequestId` that opened it and its `amount`, or `null` when there is none. The ledger tells what it keeps and judges nothing: it does not look whether the lines are those of a remittance, and it does not compare them with its own wallet changes or commands.

All remittances are read in one transaction that sees one state of the ledger, taken at `readAt`. `watermark` is the oldest transaction that was still running then, and is no place for a walk. `incarnation` is the one of the [payout control](runbooks/payout-control-incarnation.md), as a page of the walk tells it.

An id is a text of 1 to 225 characters, so that every key of it fits an entry key, and need not be a UUID. `remittances` that is missing, empty, longer than 200 or holds an id twice, and an id that is not such a text answer 400 `INVALID_REMITTANCES`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `remittances` | `list of string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `incarnation` | `string` |
| `readAt` | `instant` |
| `remittances` | `list of object` |
| `remittances[].bankClaim` | `object` |
| `remittances[].bankClaim.amount` | `int64` |
| `remittances[].bankClaim.refundRequestId` | `string` |
| `remittances[].bankClaim.status` | `one of OPEN, SETTLED, RECOVERABLE, RECOVERED` |
| `remittances[].entries` | `list of object` |
| `remittances[].entries[].key` | `string` |
| `remittances[].entries[].lineCount` | `int64` |
| `remittances[].entries[].lines` | `list of object` |
| `remittances[].entries[].lines[].accountOwner` | `string` |
| `remittances[].entries[].lines[].accountType` | `string` |
| `remittances[].entries[].lines[].amount` | `int64` |
| `remittances[].entries[].lines[].currency` | `string` |
| `remittances[].entries[].recordedAt` | `instant` |
| `remittances[].entries[].refunds` | `string` |
| `remittances[].entries[].role` | `one of DEBIT, CREDIT, REFUND, CONFIRMED, NOT_PAID, RECOVERED, REFUND_BY_ANOTHER` |
| `remittances[].id` | `string` |
| `watermark` | `string` |

### POST `/ledger/staff-alone-actions`

`POST /ledger/staff-alone-actions` counts an action a staff member takes alone toward the total of the day in `BUSINESS_TIME_ZONE` for every service, and answers `recorded` and `totalBefore`. It reads `staff`, `service`, `action`, `subject`, `amount` and `limit`, the `APPROVAL_ALONE_DAILY_LIMIT` of the caller, and records nothing once the total before is above it. Only remittance-service and payment-service call it, with `X-JayPay-Service`.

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

### POST `/ledger/top-up-entries-by-request-id`

`POST /ledger/top-up-entries-by-request-id` answers, for each id in `requestIds`, the entries that a walk of the journal names with it as `requestId`, from 0.23.0 ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). The [pass of wallet-service over its top-ups and the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) asks it about every open `ENTRY_WITHOUT_A_TOP_UP`, 200 ids a step, to learn whether the ledger still has the entries a walk found. It is a question and changes nothing: the ids are in the body because 200 of them do not fit a path. The gateway does not route it, and only wallet-service may ask: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`.

The rule is that of [`GET /ledger/top-up-entries`](#get-ledgertop-up-entries) and of [`GET /ledger/new-top-up-entries`](#get-ledgernew-top-up-entries), from the same text of SQL: an entry is answered when it is of a top-up by its accounts, is not of another flow, and its `requestId`, the owner of its `RECHARGE_SUSPENSE` account or else its key, is the id asked for. This is not the rule of [`POST /ledger/top-up-records`](#post-ledgertop-up-records), which shows no entry of an id that another flow used: an entry from `BANK` to a wallet under the id of a wallet decrease is answered here and by the walks, and not there. An entry without a transaction id is answered too.

`topUps` holds one object for each id, in the order they were sent, and `entries` is empty when the ledger has no such entry. The entries of an id are in the order of their keys. All ids are read in one transaction that sees one state of the ledger, taken at `readAt`. `watermark` is the oldest transaction that was still running then, and is no place for a walk. `incarnation` is the one of the [payout control](runbooks/payout-control-incarnation.md), as a page of the walk tells it.

An id is whatever a walk can name: the key of an entry or the owner of an account, so any text of at most 255 characters, the empty one included, and not only the form of a request id. `requestIds` that is missing, empty, longer than 200, holds an id twice, one longer than that or one that is no text answers 400 `INVALID_REQUEST_IDS`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestIds` | `list of string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `incarnation` | `string` |
| `readAt` | `instant` |
| `topUps` | `list of object` |
| `topUps[].entries` | `list of object` |
| `topUps[].entries[].entryKey` | `string` |
| `topUps[].entries[].lines` | `list of object` |
| `topUps[].entries[].lines[].accountOwner` | `string` |
| `topUps[].entries[].lines[].accountType` | `string` |
| `topUps[].entries[].lines[].amount` | `int64` |
| `topUps[].entries[].lines[].currency` | `string` |
| `topUps[].entries[].recordedAt` | `instant` |
| `topUps[].entries[].requestId` | `string` |
| `topUps[].requestId` | `string` |
| `watermark` | `string` |

### POST `/ledger/top-up-records`

`POST /ledger/top-up-records` answers, for each top-up named in `requestIds`, whether the records the ledger keeps for it agree, and the entries it posted for it. It is a question and changes nothing: the ids are in the body because 200 of them do not fit a path. All of them are read in one transaction that sees one state of the ledger, taken at `readAt`, and `watermark` is the oldest transaction that was still running then. The gateway does not route it, and only wallet-service may ask: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The [pass of wallet-service over its top-ups and the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) calls it.

`records` is `NOTHING` when the ledger has no record of the id, `AGREES` when its wallet change, command, result, opener and entries tell one story of a top-up the caller opened, and `DISAGREES` for anything else, such as a missing command, a result its entries do not carry or an id another flow used. `entries` holds the entries of a top-up alone: an id of another flow, such as a payment or a wallet increase the caller did not open, disagrees and shows none of its entries. `membershipId`, `amount` and `result` are those of the top-up when its records agree, with `result` one of `PENDING`, `FAILED`, `SUCCEEDED`, `CHARGE_REFUSED_BUT_MOVED` and `ROLLBACK_UNCONFIRMED`. A pending claim has no entries. When a separate balance change owns the id, `openedElsewhere` can accompany `DISAGREES` with no entries. Only a claim refused before charging can use this evidence to explain a collision. For `NOTHING` and `DISAGREES` the three are in the answer and `null`. `requestIds` that are missing, empty, more than 200, repeated or not well formed answer 400 `INVALID_REQUEST_IDS`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestIds` | `list of string` | yes |

Response body: `object`

| Field | Type |
| --- | --- |
| `readAt` | `instant` |
| `topUps` | `list of object` |
| `topUps[].amount` | `int64` |
| `topUps[].entries` | `list of object` |
| `topUps[].entries[].entryKey` | `string` |
| `topUps[].entries[].lines` | `list of object` |
| `topUps[].entries[].lines[].accountOwner` | `string` |
| `topUps[].entries[].lines[].accountType` | `string` |
| `topUps[].entries[].lines[].amount` | `int64` |
| `topUps[].entries[].lines[].currency` | `string` |
| `topUps[].entries[].recordedAt` | `instant` |
| `topUps[].entries[].requestId` | `string` |
| `topUps[].membershipId` | `string` |
| `topUps[].openedElsewhere` | `boolean` |
| `topUps[].records` | `one of NOTHING, AGREES, DISAGREES` |
| `topUps[].requestId` | `string` |
| `topUps[].result` | `one of PENDING, FAILED, SUCCEEDED, CHARGE_REFUSED_BUT_MOVED, ROLLBACK_UNCONFIRMED` |
| `watermark` | `string` |

### POST `/ledger/top-ups/{requestId}/claim`

wallet-service claims the request id on the ledger before asking the bank for a charge. The request uses the same `membershipId` and `amount` as [a credit](#post-ledgertop-upsrequestidcredit). The gateway does not route the claim, and it has the same caller and input checks as a credit without `held`. The member number must have no leading zeros. The claim records a top-up as `PENDING` without moving money or posting an entry. A successful first claim answers 200 with `status` `PENDING` and `answer` `NOW`. A claim for the same member and amount that is still pending answers 200 with `answer` `BEFORE`. A claim after the top-up has left `PENDING` is refused, and a different member, amount or owner is refused as on a credit.

### POST `/ledger/top-ups/{requestId}/credit`

`POST /ledger/top-ups/{requestId}/credit` credits a top-up to the wallet of `membershipId`: a pending one, or, with `held`, one whose money the ledger holds in `RECHARGE_SUSPENSE` for that reason. A credit takes a top-up the ledger has not seen. Of a credit and a void of one top-up the first to commit is the result, and the other answers 409. The gateway does not route it, and only wallet-service may send it: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The steps carry one top-up under its `requestId`, the identity of the top-up, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md). Each answers 200 with the top-up and `answer` `NOW` when it moved the ledger, or `BEFORE` when the ledger had already taken the same step, so a caller that lost an answer sends the step again. A step the state of the top-up does not follow answers 409 `TOP_UP_STEP_REFUSED`, the same `requestId` with another member or amount 409 `REQUEST_ID_REUSED`, both with the top-up as the ledger keeps it, a step that needs a top-up the ledger never saw 404 `TOP_UP_NOT_FOUND`, and a body that does not fit the step 400 `INVALID_TOP_UP_STEP`. A `requestId` that is not 1 to 64 letters, digits, '-' or '_' answers 400 `INVALID_REQUEST_ID`. A step reports money the bank moved or did not move, so the ledger does not ask membership-service and records it for the member named: wallet-service checks the member before it charges the bank. The steps move only a top-up that a step of the same caller opened, as the table `ledger_top_up_opened` keeps it: a `requestId` that an old top-up of money-service, a balance change or another flow recorded answers 409 `TOP_UP_OPENED_ELSEWHERE` and stays with that flow, also after the saga row is deleted. A `requestId` the steps opened is in turn not taken for a repeat by `POST /money/increase`, which answers 409 `REQUEST_ID_REUSED`, and a step answered 404 opens nothing. Only the saga of wallet-service sends them, for a top-up started on [`POST /wallet/top-ups`](#post-wallettop-ups), which is how every top-up of a customer runs.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `held` | one of REFUSED_CHARGE, REFUND_UNCONFIRMED | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestId` | string | yes |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `status` | one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED | yes |
| `answer` | one of NOW, BEFORE | yes |

### POST `/ledger/top-ups/{requestId}/hold`

`POST /ledger/top-ups/{requestId}/hold` keeps money the bank moved that is not credited in `RECHARGE_SUSPENSE`: `REFUSED_CHARGE` for a charge the bank refused but moved, from a pending top-up or one the ledger has not seen, and `REFUND_UNCONFIRMED` for a refund the bank did not confirm after a void. A person settles a held top-up whose saga has ended through `GET /wallet/reviews` of wallet-service. The gateway does not route it, and only wallet-service may send it: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The steps carry one top-up under its `requestId`, the identity of the top-up, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md). Each answers 200 with the top-up and `answer` `NOW` when it moved the ledger, or `BEFORE` when the ledger had already taken the same step, so a caller that lost an answer sends the step again. A step the state of the top-up does not follow answers 409 `TOP_UP_STEP_REFUSED`, the same `requestId` with another member or amount 409 `REQUEST_ID_REUSED`, both with the top-up as the ledger keeps it, a step that needs a top-up the ledger never saw 404 `TOP_UP_NOT_FOUND`, and a body that does not fit the step 400 `INVALID_TOP_UP_STEP`. A `requestId` that is not 1 to 64 letters, digits, '-' or '_' answers 400 `INVALID_REQUEST_ID`. A step reports money the bank moved or did not move, so the ledger does not ask membership-service and records it for the member named: wallet-service checks the member before it charges the bank. The steps move only a top-up that a step of the same caller opened, as the table `ledger_top_up_opened` keeps it: a `requestId` that an old top-up of money-service, a balance change or another flow recorded answers 409 `TOP_UP_OPENED_ELSEWHERE` and stays with that flow, also after the saga row is deleted. A `requestId` the steps opened is in turn not taken for a repeat by `POST /money/increase`, which answers 409 `REQUEST_ID_REUSED`, and a step answered 404 opens nothing. Only the saga of wallet-service sends them, for a top-up started on [`POST /wallet/top-ups`](#post-wallettop-ups), which is how every top-up of a customer runs.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `held` | one of REFUSED_CHARGE, REFUND_UNCONFIRMED | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestId` | string | yes |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `status` | one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED | yes |
| `answer` | one of NOW, BEFORE | yes |

### POST `/ledger/top-ups/{requestId}/release`

`POST /ledger/top-ups/{requestId}/release` takes the money of a held top-up out of `RECHARGE_SUSPENSE` as refunded, for the `held` it names. The gateway does not route it, and only wallet-service may send it: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The steps carry one top-up under its `requestId`, the identity of the top-up, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md). Each answers 200 with the top-up and `answer` `NOW` when it moved the ledger, or `BEFORE` when the ledger had already taken the same step, so a caller that lost an answer sends the step again. A step the state of the top-up does not follow answers 409 `TOP_UP_STEP_REFUSED`, the same `requestId` with another member or amount 409 `REQUEST_ID_REUSED`, both with the top-up as the ledger keeps it, a step that needs a top-up the ledger never saw 404 `TOP_UP_NOT_FOUND`, and a body that does not fit the step 400 `INVALID_TOP_UP_STEP`. A `requestId` that is not 1 to 64 letters, digits, '-' or '_' answers 400 `INVALID_REQUEST_ID`. A step reports money the bank moved or did not move, so the ledger does not ask membership-service and records it for the member named: wallet-service checks the member before it charges the bank. The steps move only a top-up that a step of the same caller opened, as the table `ledger_top_up_opened` keeps it: a `requestId` that an old top-up of money-service, a balance change or another flow recorded answers 409 `TOP_UP_OPENED_ELSEWHERE` and stays with that flow, also after the saga row is deleted. A `requestId` the steps opened is in turn not taken for a repeat by `POST /money/increase`, which answers 409 `REQUEST_ID_REUSED`, and a step answered 404 opens nothing. Only the saga of wallet-service sends them, for a top-up started on [`POST /wallet/top-ups`](#post-wallettop-ups), which is how every top-up of a customer runs.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `held` | one of REFUSED_CHARGE, REFUND_UNCONFIRMED | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestId` | string | yes |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `status` | one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED | yes |
| `answer` | one of NOW, BEFORE | yes |

### POST `/ledger/top-ups/{requestId}/void`

`POST /ledger/top-ups/{requestId}/void` ends a pending top-up that moved nothing, so that a late credit of it is refused. It takes a top-up the ledger has not seen, and takes no `held`. The gateway does not route it, and only wallet-service may send it: any other caller gets 403 `TOP_UPS_NOT_FOR_THIS_SERVICE`, and one that names no service 403 `SERVICE_NOT_NAMED`. The steps carry one top-up under its `requestId`, the identity of the top-up, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md). Each answers 200 with the top-up and `answer` `NOW` when it moved the ledger, or `BEFORE` when the ledger had already taken the same step, so a caller that lost an answer sends the step again. A step the state of the top-up does not follow answers 409 `TOP_UP_STEP_REFUSED`, the same `requestId` with another member or amount 409 `REQUEST_ID_REUSED`, both with the top-up as the ledger keeps it, a step that needs a top-up the ledger never saw 404 `TOP_UP_NOT_FOUND`, and a body that does not fit the step 400 `INVALID_TOP_UP_STEP`. A `requestId` that is not 1 to 64 letters, digits, '-' or '_' answers 400 `INVALID_REQUEST_ID`. A step reports money the bank moved or did not move, so the ledger does not ask membership-service and records it for the member named: wallet-service checks the member before it charges the bank. The steps move only a top-up that a step of the same caller opened, as the table `ledger_top_up_opened` keeps it: a `requestId` that an old top-up of money-service, a balance change or another flow recorded answers 409 `TOP_UP_OPENED_ELSEWHERE` and stays with that flow, also after the saga row is deleted. A `requestId` the steps opened is in turn not taken for a repeat by `POST /money/increase`, which answers 409 `REQUEST_ID_REUSED`, and a step answered 404 opens nothing. Only the saga of wallet-service sends them, for a top-up started on [`POST /wallet/top-ups`](#post-wallettop-ups), which is how every top-up of a customer runs.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `held` | one of REFUSED_CHARGE, REFUND_UNCONFIRMED | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `requestId` | string | yes |
| `membershipId` | string | yes |
| `amount` | integer | yes |
| `status` | one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, VOIDED, CHARGE_REFUSED_BUT_MOVED | yes |
| `answer` | one of NOW, BEFORE | yes |

### POST `/ledger/transfers/confirm`

`POST /ledger/transfers/confirm` moves a bank transfer the bank confirmed to the bank. Only remittance-service calls it.

`POST /ledger/transfers/confirm` takes `{"requestId":"<request id of the decrease>"}` and moves a bank transfer from the bank transfer clearing to the bank once, answering with the request. A decrease that did not credit the bank transfer clearing, or that the ledger does not hold, moves nothing. A transfer the bank refused stays in the clearing until its refund reverses it.

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

### POST `/ledger/wallets/reserved/recount`

`POST /ledger/wallets/reserved/recount` sets what the wallet of `membershipId` reserves to what its open holds still set aside, with `reasonCode`, `reason` and the staff member from `X-JayPay-Staff`. It takes the row of the wallet before it reads the holds. A hold that is being opened or ended at that moment writes its own change to the wallet after the recount, so `reservedAfter` is what the committed holds set aside and the wallet may already reserve another amount when the answer arrives. No ledger entry is written, no money moves and no hold changes. A row of `wallet_reserved_recount` keeps the amount before and after, the staff member, the reason and the reference. A wallet that reserves what its holds set aside answers 409 `RESERVED_NOT_DIFFERENT` and writes nothing, a `membershipId` that is not a string of digits without leading zeros 400 `INVALID_WALLET_TO_RECOUNT`, and a member without a wallet 404 `WALLET_NOT_FOUND`.

Request body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `membershipId` | string | yes |
| `reasonCode` | string | yes |
| `reason` | string | yes |
| `reference` | string | no |

Response body: `object`

| Field | Type | Required |
| --- | --- | --- |
| `recountId` | integer | yes |
| `membershipId` | string | yes |
| `reservedBefore` | integer | yes |
| `reservedAfter` | integer | yes |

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

`POST /money/create-member-money` creates a wallet.

`POST /money/create-member-money` creates a wallet with the balance 0, or gives an identifier to the wallet that a top-up already created. A wallet keeps the first identifier it got. The body is the object below or the member number as a JSON string. A `membershipId` that is missing or is not a member number, 1 to 18 digits, answers 400 with `{"error":"INVALID_MEMBERSHIP_ID"}` and opens no wallet.

Request body: `object`

| Field | Type |
| --- | --- |
| `membershipId` | `string` |

Response body: none

### POST `/money/decrease`

`POST /money/decrease` lowers a wallet synchronously.

`POST /money/decrease` checks the member and takes the amount from the balance. A balance lower than the amount answers with the status `2` and stays as it was. A decrease that also names `merchantId`, a member number, and `fee`, a whole number from 0 to the amount, is a payment to that merchant in the ledger. Another fee answers 400 with `{"error":"INVALID_FEE"}` and writes nothing. payment-service sends both. A decrease with `"bankTransfer":true` is money that leaves for a bank account, and waits in the bank transfer clearing until the bank confirms it. remittance-service sends it for a remittance to a bank account.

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

`POST /money/decrease/void` makes the request id of a decrease void before it was applied, and says whether it could. payment-service and remittance-service call it.

`POST /money/decrease/void` does the same for a decrease, decision [0091](decisions/archive/0.15.0/0091-a-payment-in-review-is-closed-by-voiding-its-debit-first.md): it takes `requestId`, `targetMembershipId` and `amount`, stores the `VOIDED` row when no change holds the id, and answers `VOIDED`, `FAILED` for a decrease that was refused, or `APPLIED`. A decrease under a voided id, with or without a merchant, answers with the status `4` and moves no money, and a refund of it is refused with `DECREASE_NOT_APPLIED`. payment-service calls it when a person closes a payment in review, payment-service and remittance-service call it after their decrease answered 500 `ENTRY_NOT_POSTABLE`, and the gateway does not route it.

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

`POST /money/increase` tops a wallet up synchronously.

`POST /money/increase` checks the member and adds the amount to the balance. A member without a wallet gets one. A member that does not exist or is not valid answers with the status `2`.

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

`POST /money/increase/void` makes the request id of an increase void before it was applied, and says whether it could.

`POST /money/increase/void` takes the body of an increase and makes sure that the increase with that `requestId` is never applied, decision [0055](decisions/archive/0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md). It stores a `wallet_change` row with the status `VOIDED` through the insert on the primary key with which an increase takes its id, so an increase and a void at once end with exactly one of them: the second waits for the first and reads its row. It writes no ledger entry and changes no balance. It answers 200 with `requestId` and `outcome`: `VOIDED`, `FAILED` for an increase that was refused, `APPLIED` for one that was applied, and `NOT_SETTLED` for a top-up that is pending or whose money the ledger holds. An increase under a voided id answers with the status `4` and moves no money, and a void with another member or amount than the stored change answers 409 with `REQUEST_ID_REUSED`. remittance-service calls it before a refund by hand, and the gateway does not route it.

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

### POST `/money/jobs/{name}/pause`

`POST /money/jobs/{name}/pause` keeps the job from starting a run until `until`. A run that is open ends `STOPPED` after the part it is in. While the job is paused the evidence of the bank is still taken, and the merchants whose payments wait get no other batch. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/pause`](#post-walletjobsnamepause).

### POST `/money/jobs/{name}/resume`

`POST /money/jobs/{name}/resume` ends the pause of the job before its time and starts nothing. The run of the next slot goes on after the last payment of each batch. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/resume`](#post-walletjobsnameresume).

### POST `/money/jobs/{name}/run-now`

`POST /money/jobs/{name}/run-now` asks for one run of the job outside its schedule, which the next look starts, a few seconds later. With no work the run ends `DONE` with no payment. It takes the body and gives the answer and the errors of [`POST /wallet/jobs/{name}/run-now`](#post-walletjobsnamerun-now).

### POST `/money/member-money`

`POST /money/member-money` returns the wallets of the given members.

`POST /money/member-money` returns the wallets of a list of member ids. money-aggregation-service uses it to read balances. A list that is missing, or that holds a value that is not a member number, 1 to 18 digits, answers 400 with `{"error":"INVALID_MEMBERSHIP_ID"}`.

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

### POST `/money/refund`

`POST /money/refund` gives a decrease back to its member. A refund of a payment that would leave the merchant owed less than its open holds set aside answers 409 `MERCHANT_MONEY_HELD` and records nothing.

`POST /money/refund` gives back a decrease that succeeded, whatever the state of the member is now. `refundedRequestId` is the request id of that decrease, and money-service adds its amount to the wallet of its member without asking membership-service, as the increase `1`. A repeated `requestId` answers with the first result. A refund that names no decrease that succeeded, or a decrease that another `requestId` already refunded, answers 409 with `{"error":"NOT_REFUNDABLE"}` and writes nothing. The answer says why in `reason`: `NO_DECREASE` when the id names no decrease, `DECREASE_NOT_APPLIED` when that decrease did not succeed, `ALREADY_REFUNDED` when another request refunded it, with that request id in `refundedBy`, `REFUNDED_IN_PART` when refunds of a payment took a part of it, and `NOT_WAITING_FOR_THE_BANK` when a refund ahead of the bank names a decrease that waits for no bank. The `wallet_change` row of a refund keeps the refunded id in the unique column `refunded_request_id`, so a decrease is refunded once. A refund that 0.4.0 refused as an increase for a member that was not valid, and stored under the same `requestId`, is applied when it comes back as a refund.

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

**Every answer with a payment**

Every answer with a payment carries `paymentId`, `publicId`, `requestId`, `requestMembershipId`, `franchiseId`, `requestPrice`, `feeRateBasisPoints`, `fee`, `payout`, `paymentStatus`, `confirmation`, `sweepAttempts`, `requestedAt` and `approvedAt`, in that order. `sweepAttempts` is how many times the sweep tried to confirm the debit. `confirmation` says how far the confirmation of a `REQUESTED` payment got and is null for any other status: `CONFIRMING` before the first sweep, `RETRYING` while the sweep tries it again, and `IN_REVIEW` once the sweep gave up and the payment waits on the Reviews page for a staff member, see [Payment](flow-states.md#payment). `make smoke` pays a merchant, repeats the payment, pays above the balance, checks that no staff role may settle a payment by hand, checks that the settlement job settles the payment once the bank holds its payout, and checks that a merchant an operator switched off keeps its paid payment out of the settlement list and is refused a new payment, and is paid at the fee rate the operator set once it is switched on again. It also checks that a change without a reason is refused, that the merchant answers why it is switched off, and that staff reads who changed its terms and the merchant reads the same history without the names. It also issues an API key as the merchant on the customer site, opens a checkout session with the key through the gateway and is refused without one, approves it as the member, reads it as `PAID` with the key, lists the key on the admin console, where an operator revokes it with a reason and a viewer is refused, and is refused with the key once it is revoked.

**Public ids**

A payment, a refund and a payout made from release 0.20.0 on have a public id, the id meant for the outside, decision [0144](decisions/archive/0.19.0/0144-a-resource-seen-outside-gets-a-uuid-v7-public-id-and-keeps-its-bigint-key-inside.md). It is a UUID v7 that payment-service makes when it stores the row, written as a prefix and 32 lowercase hex digits: `pay_` for a payment, `rfd_` for a refund and `po_` for a payout. Every answer with a payment, a refund or a payout carries it as `publicId`, right behind `paymentId`, `refundId` or `payoutId`: the answers with a payment above, the payments, the refunds and the payouts of a merchant, the reviews, the unpaid payments, and the payouts and refunds of the settlement site. `publicId` is null for a row made before that release until payment-service gives the row one in the background, see [the metrics of payment-service](observability.md#metrics-of-payment-service), and a client must not rely on it until a later release promises it for every row, see [#557](https://github.com/chrysaor/jaypay-rs/issues/557). An issued public id never changes: a request sent again under the same `requestId` or `Idempotency-Key` answers the one its first request got. An answer that names a payment by its `paymentId` carries the public id of that payment next to it: `paymentPublicId` of a refund and of a checkout session, and `publicId` of each entry of `payments` of a payout of a merchant, null while the payment has none or, for a session, has no payment. The numeric ids stay as they are: the paths, the `before` and `after` marks of the pages, the references between resources and the webhooks still carry them, and the webhooks and the statement carry no public id. The CSV exports of the payouts, the refunds and the unpaid payments of the settlement site have the column `publicId` after the earlier columns, and the export of the refunds has `paymentPublicId` as its last column, so a reader that takes the columns by position still reads the earlier ones where they were. The one request that takes a public id is the `publicId` filter of `GET /merchants/{merchantId}/payments` below.

**API keys and checkout sessions**

A merchant asks for the payment of one order from its own server, sends the member to JayPay to approve it, and reads the result from its server afterwards. Decision [0044](decisions/archive/0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md). The gateway routes all seven, see [gateway](services.md#gateway): the three of the keys on the customer site for the signed-in merchant, their list on the admin console for every staff role and the revocation for an operator, the two of the checkout screen on the customer site behind the customer token, and the two a key opens on the customer site without a token check, because the key is the proof. The header `X-JayPay-Customer-Site` that the gateway sets on those two changes nothing, because neither reads who is signed in.

- `POST /merchants/{merchantId}/api-keys` creates a key for a merchant and answers `keyId`, `key`, `prefix` and `createdAt`. The key is `jp_` and 64 hex digits, from 32 bytes of the operating system's random source, and this answer is the only place it is ever shown. The table `merchant_api_key` stores its SHA-256 hash, its first 11 characters as `prefix`, and the times it was created and revoked. A merchant holds any number of keys. A member that was not [admitted](#put-merchantsmerchantidadmission) answers 404 `MERCHANT_NOT_FOUND`, as `PUT /merchants/{merchantId}` does.
- `GET /merchants/{merchantId}/api-keys` lists `keyId`, `prefix`, `scopes`, `createdAt` and `revokedAt` of each key, newest first, and never the key or its hash. It answers `keys` and `nextBefore`, and takes `size`, 1 to 200 and 50 when it is not sent, and `before`.
- A key carries `scopes`, one or more of `CHECKOUT`, which opens and reads checkout sessions, `READ`, which reads the merchant, its payments, payouts, reconciliation and refunds, and `REFUND`, which asks for a refund, and `WEBHOOK`, which manages the webhook endpoints and the deliveries of the merchant. `POST /merchants/{merchantId}/api-keys` takes an optional body `{"scopes": [...]}`, and without a body the key gets `CHECKOUT`, `READ` and `REFUND`, not `WEBHOOK`. An empty list, an unknown scope or a list that is not one answers 400 `INVALID_SCOPES`. A key without the scope of a request answers 403 `API_KEY_SCOPE_MISSING`. The migration `0015` gives every key issued before it all three, so a key keeps doing what it did, see decision [0073](decisions/archive/0.15.0/0073-refunds-are-controlled-for-each-merchant-and-over-the-limit-of-a-day-wait-for-another-operator.md). The migration `0017` lets `scopes` name `WEBHOOK` and gives it to no key, see decision [0074](decisions/archive/0.15.0/0074-a-merchant-is-told-about-its-refunds-by-a-signed-webhook-sent-at-least-once-from-the-outbox.md).
- `DELETE /merchants/{merchantId}/api-keys/{keyId}` revokes a key and answers it with `revokedAt`. Sent again, it answers the same time. A key of another merchant or an unknown `keyId` answers 404 `API_KEY_NOT_FOUND`. The next request with a revoked key is refused, because each request reads the key.
- Creating and revoking a key write a row to `merchant_api_key_change` in the same transaction, with the key id and `ISSUED` or `REVOKED`, never the key or its hash, and a trigger refuses every update and delete of the rows. A request of the customer site is recorded as `MEMBER`. Every other request sends `reasonCode`, `reason` and an optional `reference` as JSON and the staff member in `X-JayPay-Staff`, and is refused with 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN` or 403 `STAFF_NOT_NAMED` without them. A key revoked again writes no row. `GET /merchants/{merchantId}/api-key-changes` lists the rows newest first, a page at a time, and reads the request as the reads below do, naming the staff member only to the admin console. Decision [0069](decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md).
- The three answer 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member than the one signed in, and a request without the mark of the site passes, the rule of `GET /payment/history/{membershipId}`.
- `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` take the key as `Authorization: Bearer <key>`, which needs the scope `CHECKOUT`. A request without one, with one that is malformed, unknown or revoked, or with more than one `Authorization` header answers 401 `INVALID_API_KEY`, the same for each. The key and its hash are in no log line, span or error body: the log names a key by its `keyId`.
- `POST /checkout/sessions` takes `orderId`, 1 to 64 letters, digits, `-` or `_`, `amount`, a whole number of won from 1 to 10000000 as in `POST /payment/request`, `orderName`, 1 to 100 characters, and `returnUrl`, and stores a row of `checkout_session` that expires 15 minutes later. Its `sessionId` is `cs_` and 32 hex digits from 16 random bytes. `returnUrl` is at most 2048 printable ASCII characters and starts with `https://` and a host, or with `http://localhost` or `http://127.0.0.1`, each with or without a port, for development. Anything else, and a URL with a user name before the host or a backslash, answers 400 `INVALID_RETURN_URL`. The other fields answer 400 `INVALID_ORDER_ID`, `INVALID_AMOUNT` and `INVALID_ORDER_NAME`.
- A merchant has one session for an `orderId`, through `INSERT ... ON CONFLICT (merchant_id, order_id) DO NOTHING`. The same `orderId` with the same `amount`, `orderName` and `returnUrl` answers the first session as it is now, whatever its status, and with any of them different 409 `ORDER_ID_REUSED`. A session that expired is answered as it is, with the status `EXPIRED`, or `PAID` when a payment took it before it expired, so the same order never opens a second session, and the merchant opens a new one under another `orderId`. Two merchants may use the same `orderId`.
- A merchant that is switched off answers 400 `MERCHANT_SUSPENDED` and gets no session, as it gets no payment. A member that was not [admitted](#put-merchantsmerchantidadmission) answers 400 `INVALID_MERCHANT` and gets no session, as it gets no payment, also with a key it still holds.
- `GET /checkout/sessions/{sessionId}` answers the session of the merchant the key belongs to. A session of another merchant, an unknown id and a malformed id answer the same 404 `SESSION_NOT_FOUND`.
- `GET /payment/checkout/{sessionId}` answers the same fields to whoever holds the id, for the checkout screen. It takes no key.
- `POST /payment/checkout/{sessionId}/approve` takes `{"membershipId":"<the paying member>"}` and answers 403 `NOT_YOUR_MEMBERSHIP` the way `POST /payment/request` does. It then is that request: the payment has the `sessionId` as its `requestId`, the merchant and the amount of the session and the paying member, so the checks, the fee, the debit, the 503 `PAYMENT_NOT_CONFIRMED`, the 409 `PAYMENT_BEING_CLOSED` and the sweep are those above, and a second approval by the same member answers the stored payment and takes nothing. A member who approves a session another member approved, or one whose id a payment of something else took, answers 409 `SESSION_ALREADY_APPROVED`. A session that expired before any approval answers 409 `SESSION_EXPIRED` and stores no payment.
- A session stores no status. Each read takes it from the payment under its id: no payment is `OPEN`, or `EXPIRED` once the 15 minutes are over, a `REQUESTED` payment is `OPEN` even after them, `PAID` and `SETTLED` are `PAID`, and `FAILED` is `FAILED`. `paymentStatus` is the status of that payment itself, `REQUESTED`, `PAID`, `SETTLED` or `FAILED`, and null while the session has no `paymentId`, so it tells a payment that is paid out from one that is only paid while `status` keeps its four values for the SDK. So the status of a session and its payment cannot differ, and a payment the sweep finishes shows on the session at the next read. A payment under the id that went to another merchant or took another amount, which `POST /payment/request` accepts from a member who knows the id, reads `FAILED` without a `paymentId` and never `PAID`.
- A `FAILED` session stays failed, as a failed `requestId` does: a balance below the amount ends it, and the merchant opens a session under another `orderId` for the next attempt.

Every answer with a session carries `sessionId`, `merchantId`, `orderId`, `orderName`, `amount`, `returnUrl`, `status`, `paymentId`, which is null until a payment of the session exists, `createdAt`, `expiresAt` and `paymentStatus`, in that order.

**The order of a payment**

A merchant finds a payment, a refund and a line of its statement by the order id it gave. Decision [0092](decisions/archive/0.15.0/0092-a-payment-stores-the-order-id-of-its-merchant-and-an-order-is-paid-once.md).

- `payment.order_id`, payment migration `0037`, holds the `orderId` of the checkout session the payment took: the session whose `sessionId` is the `requestId`, of the same merchant and the same amount. A payment of `POST /payment/request` has no session and no order, so its `order_id` is null and every answer with an `orderId` shows null. The merchant console names it `No order id`.
- payment-service names the column in the `INSERT` that stores the payment and reads the session in that statement, see decision [0236](decisions/archive/0.22.0/0236-payment-service-names-the-order-of-a-payment-in-its-insert-and-the-trigger-stays-one-more-release.md). The migration `0037` gives the payments stored before it the order of their session by the same rule.
- The unique index `payment_of_order` on `(franchise_id, order_id)`, for the rows with an order, keeps one payment for an order of a merchant and answers the search by order. A merchant has one session for an `orderId` and a session has one payment, so the index refuses nothing that the sessions allow: an `orderId` sent again with the same order answers the first session and its payment, with another amount, name or return URL 409 `ORDER_ID_REUSED`, and a session that failed or expired stays so. Two merchants may use the same `orderId`.
- The order shows wherever the merchant reads the payment: `orderId` of `GET /merchants/{merchantId}/payments` with its filter `orderId`, of every refund, of each line of the statement, and of `data.payment` in a webhook event. Each reads `payment.order_id`, so they cannot differ.

**What a merchant reads**

A merchant checks its own sales and payouts: the payments it received, the sum of a period, its payouts, why a paid payment is not paid out yet, and whether it is switched off. Decision [0064](decisions/archive/0.14.0/0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md).

- Who reads. `GET /merchants/{merchantId}/payments`, `.../payments/summary`, `.../statistics`, `.../payouts`, `.../changes`, `.../api-key-changes` and `GET /merchants/{merchantId}` read the request in this order. A request of the customer site, with `X-JayPay-Customer-Site`, reads only the merchant whose member number is `X-JayPay-Member-Id`, and any other answers 403 `NOT_YOUR_MEMBERSHIP`. A request of the admin console, with `X-JayPay-Staff`, reads any merchant, and its `Authorization` header, which holds the staff token, is not read as an API key. Any other request with an `Authorization` header must carry an API key that is not revoked, and answers 401 `INVALID_API_KEY` otherwise, as the checkout sessions do, and 403 `NOT_YOUR_MERCHANT` with the key of another merchant. A request with none of the three reads any merchant, as the other endpoints of the service trust the network. A `merchantId` that is not a member number answers 400 `INVALID_MERCHANT_ID`.
- The gateway routes the reads, the statistics, the statement, the refunds, the refund controls, the webhook endpoints and deliveries and the API keys of a merchant on the customer site for the signed-in member, for the merchant console of the customer site, and the five lists on the admin console for every staff role. Hiding a route is not the check: each of them answers 403 `NOT_YOUR_MEMBERSHIP` to a member of the customer site that names another merchant, and 404 `PAYMENT_NOT_FOUND` for a payment of another merchant. The admin console routes no registration and no rotation of a webhook endpoint, so a signing secret leaves only to the merchant, and no creation of an API key, see decision [0078](decisions/archive/0.15.0/0078-the-merchant-console-reads-its-statistics-from-the-query-of-its-summary.md). The gateway carries an API key only to the two endpoints of the checkout sessions, see [gateway](services.md#gateway).
- `GET /merchants/{merchantId}/payments` lists the payments of the merchant newest first by `paymentId`, each with `paymentId`, `publicId`, `requestId`, `orderId`, `amount`, `feeRateBasisPoints`, `fee`, `payout`, `paymentStatus`, `confirmation` and `sweepAttempts`, as in every answer with a payment, `unpaidReason`, `requestedAt`, `approvedAt`, `refundedAmount`, what its refunds took, refused ones left out, and `refundableAmount`, what is left of a `PAID` payment whose payout has not started and 0 otherwise. `orderId` is `payment.order_id`, the order of the checkout session the payment took, and null for a payment of `POST /payment/request`, see The order of a payment above. `unpaidReason` is the reason of `GET /settlement/unpaid-payments` for a `PAID` payment and null for any other status, so `PAID` and `SETTLED` tell paid from paid out. It filters by `status`, one of the four or 400 `PAYMENT_STATUS_UNKNOWN`, by `orderId`, or 400 `INVALID_ORDER_ID`, which the index `payment_of_order` answers, by `publicId`, the public id of one payment as `pay_` and 32 lowercase hex digits sent once, or 400 `INVALID_PUBLIC_ID`, and by `from` and `to`. A public id of a payment of another merchant finds nothing, as every filter of the list only reads the payments of `{merchantId}`.
- `GET /merchants/{merchantId}/payments/summary` sums the `PAID` and `SETTLED` payments of a period: `count`, `sales`, the sum of the amounts, `fees`, `paidOut`, the payouts of the `SETTLED` ones, and `notPaidOut`, the payouts of the `PAID` ones, and `refunds`, the amounts refunded, with `merchantId`, `from` and `to`. `fees`, `paidOut` and `notPaidOut` are what is left after the refunds. Each payment stores its fee and its payout and the two add up to its amount, so `sales - refunds` is `paidOut + fees + notPaidOut`, and the sums are those of the same period of the list. A merchant without payments answers zeros. It also answers `grossFees`, the fees before the refunds, `payments`, every payment of the period whatever its status, `failed`, the `FAILED` ones, `waitingForPayout`, the `PAID` ones, `timedPayouts`, the `SETTLED` ones that hold both `approvedAt` and `settledAt`, and `secondsToPayout`, the sum of their whole seconds from approval to payout, so the average time to a payout is `secondsToPayout / timedPayouts`.
- `GET /merchants/{merchantId}/statistics?from=...&to=...&unit=...&timeZone=...` answers the figures of the summary for each `DAY`, `WEEK` or `MONTH` of a period, as `buckets`, each with `start` and the figures, and `total`, the summary of the whole period. Both come from one SQL fragment of payment-service, the one the summary runs, so the buckets add up to `total` and `total` is the summary of the same `from` and `to`. A bucket starts at midnight in `timeZone`, an IANA name that PostgreSQL knows, `UTC` when it is not sent, a week on Monday, and a month on its first day, and `start` is that instant in UTC. The first and the last bucket can hold part of a day, a week or a month, as the period cuts them, and a bucket without payments is left out. `from` and `to` are required and at most 366 days apart, or 400 `STATISTICS_PERIOD_REQUIRED` or `STATISTICS_PERIOD_TOO_LONG`. Another `unit`, or one sent twice, answers 400 `STATISTICS_UNIT_UNKNOWN`, and a zone PostgreSQL does not know 400 `TIME_ZONE_UNKNOWN`. It answers the callers of the summary.
- `GET /merchants/{merchantId}/payouts` lists the payouts of the merchant, the batches first, newest first, and then the attempts of the old sender, newest first by `payoutId`, decision [0319](decisions/0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md). `before` is the `nextBefore` of the page before: the `payoutId`, a number as before, when the last row was a payout of the old sender, and the string `batch-` and the id of the batch when it was a batch. Anything else answers 400 `INVALID_PAGE`. Without a batch, which is the case until `PAYMENT_PREPARE_PAYOUTS` is on, the answer is as it was before with new fields only. A batch is one payout for all its payments. It, and no other, has null for `payoutId`, `publicId`, `bankName`, `bankAccountNumber` and the `attempt` of its payments, `payout-batch-` and its id as `requestId`, and its day as `payoutDay`. It is `UNCONFIRMED` while it has no outcome, `PAID` once the ledger confirmed that the money moved, with `returned` true once the bank sent it back, and `REFUSED` once the bank refused it. A batch that ended as not sent or as cancelled paid nothing and is not listed: its payments wait with a reason of their own and go into a later batch. The money a merchant received is so the sum of the payouts that are paid and not `returned`. Each has `payoutId`, `publicId`, `requestId`, `amount`, `bankName`, `bankAccountNumber`, `payoutStatus`, `notPaidReason`, `PAYOUT_UNCONFIRMED`, `PAYOUT_PROCESSING`, `PAYOUT_NEEDS_REVIEW`, `PAYOUT_NOT_SENT`, `PAYOUT_CLOSED_WITHOUT_THE_BANK` for a payout a staff member closed as not paid before the bank answered for it, or `PAYOUT_REFUSED` and null once its money moved, `refusalCode`, the code the bank gave for a refusal and null otherwise, `requestedAt`, `answeredAt`, `payoutDay`, null for a payout of the old sender, `paymentCount`, how many payments the payout covers, and `payments`, the `paymentId`, `publicId` and `attempt` of the first 100 of them. It filters by `from` and `to`.
- A list takes `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, and answers `nextBefore`, null on the last page, so a row that arrives while the merchant pages does not move the rows of the pages after it. Another `size` or `before`, or one sent twice, answers 400 `INVALID_PAGE`. `from` and `to` are RFC 3339 instants compared with `requestedAt`, `from` included and `to` not, and either may be left out. A period that ends before it starts or a time that does not parse answers 400 `INVALID_PERIOD`.
- `GET /merchants/{merchantId}` answers `merchantStatus`, `SUSPENDED` while the merchant is switched off, and since when and why in `suspendedAt`, `suspensionReasonCode` and `suspensionReason`.
- `GET /merchants/{merchantId}/changes` lists the changes of the fee rate and the status of the merchant newest first by `changeId`, each with `changeId`, `term`, `FEE_RATE` or `STATUS`, `valueBefore`, null for the first value, `valueAfter`, `reasonCode`, `reason`, `reference`, `changedBy`, `STAFF` or `SYSTEM`, `staff` and `changedAt`. `staff` names the staff member only to a request of the admin console, with `X-JayPay-Staff` and without `X-JayPay-Customer-Site`, and is null for the merchant. It reads the request as the other reads do, pages with `size` and `before`, and answers 404 `MERCHANT_NOT_FOUND` for a member without a record. The admin console shows it under the terms of the merchant. Decision [0066](decisions/archive/0.14.0/0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md).
- The migration `0006` adds the indexes `payment_of_merchant` on `(franchise_id, payment_id)` and `payout_of_merchant` on `(merchant_id, payout_id)`, which the lists and the summary read.

**Reports of the settlement site**

payment-service answers the reports of the settlement site from `settlement-clickhouse`, a ClickHouse that copies `payment`, `old_payout`, `payout_batch`, `ledger_entry` and `ledger_line` from PostgreSQL every minute, decision [0088](decisions/archive/0.15.0/0088-the-reports-of-the-settlement-site-read-copies-that-a-clickhouse-of-their-own-makes-from-postgresql.md). PostgreSQL holds the truth: nothing that decides a payment, a payout or a refund reads a copy, and no report writes anything.

- payment migration `0030` creates the role `clickhouse_payment`, which may `SELECT` the columns `payment_id`, `franchise_id`, `request_price`, `fee`, `payout`, `refunded_amount`, `refunded_fee`, `payment_status`, `requested_at`, `approved_at` and `settled_at` of `payment` and `payout_id`, `merchant_id`, `amount`, `payout_status`, `requested_at` and `answered_at` of `payout`, and payment migration `0082` adds `batch_id`, `merchant_id`, `amount`, `outcome`, `concluded_at` and `return_number` of `payout_batch`. It may read nothing else. money migration `0020` creates `clickhouse_money`, which may `SELECT` `ledger_entry` and `ledger_line`. A migration leaves the role without a login, and `infra/docker/postgres/create-databases.sh` sets the login and the password `SETTLEMENT_COPY_PASSWORD` when PostgreSQL starts. The previous release runs on all of them.
- `infra/docker/settlement-clickhouse/config.d/settlement.xml` names PostgreSQL in two named collections and, at every start of the server, drops and creates the tables over PostgreSQL in the database `settlement_source`, the copies, the refreshable materialized views `copy_of_<table>` and the views of the reports in the database `settlement`. `users.d/settlement.xml` holds the one user, `settlement_site`, which is read-only, reads the database `settlement` and `system.view_refreshes`, and whose query ends after 10 seconds or 10000 rows. It reads no table of `settlement_source` and no named collection, and the users `default`, `otel` and `grafana` do not exist on this server.
- The copy of the payouts of one payment is named `old_payout` since 0.23.0, after the table that keeps them, and no longer `payout`. `GET /settlement/payouts`, `GET /merchants/{merchantId}/payouts` and the export of the payouts answer those payouts with the fields and ids of before, and none of them is open any more: a list of `UNCONFIRMED`, `PROCESSING` or `NEEDS_REVIEW` holds batches only.
- `GET /settlement/reports/copies` answers `copiedEverySeconds`, 60, `behindAfterSeconds`, 180, and each copy with `copy`, `state`, `copiedAt`, `ageSeconds`, `lastTriedAt`, `nextTryAt`, `failure`, the message of its last refresh when that failed, and `tookMilliseconds`, how long its last copy that succeeded took, null before the first. A copy is `CURRENT`, `BEHIND` once it is older than 180 seconds, or `NEVER_COPIED`, and the age of a copy that was never made counts from the start of ClickHouse.
- `GET /settlement/reports/sales`, `/settlement-times`, `/payables`, `/failed-payments` and `/by-domain` take `from` and `to`, days in UTC as `YYYY-MM-DD`, both included, the last 30 days when neither is sent and at most 366 days, or 400 `INVALID_RANGE`. `sales`, `payables` and `failed-payments` take `merchantId`, digits only, or 400 `INVALID_MERCHANT`, which `settlement-times` and `by-domain` answer to any `merchantId`. `by-domain` takes `domain`, one of `TOP_UP`, `PAYMENT`, `REFUND`, `PAYOUT`, `REMITTANCE`, `WITHDRAWAL`, `ADJUSTMENT`, `BANK` and `OTHER`, or 400 `INVALID_DOMAIN`, which every other report answers to any `domain`. Each answers `copiedAt`, `ageSeconds` and `state` of the oldest copy it read, `copies`, the copies it read as above, `from`, `to`, `truncated`, true when more than 1000 rows matched, and `rows`, newest day first. payment-service reads the state of the copies before the rows, so the rows are never older than `copiedAt`.
- `sales` reads `payment`, `payout` and `payout_batch`. A row is a merchant and a day: `payments`, `sales`, `fees`, `refunded` and `feesGivenBack` of the `PAID` and `SETTLED` payments requested that day, and `payouts` and `paidOut` of the payouts `PAID`, `PAID_DESPITE_REFUSAL`, `CLOSED_AS_PAID` and `CLOSED_BUT_PAID` by the day of the answer of the bank, or of the request when it has none, together with the batches that moved and did not come back, one payout each, by the day the ledger confirmed them. A batch the bank sends back later leaves the day it was counted on, and the batch that pays its payments again counts on its own day, so no money is counted twice, decision [0319](decisions/0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md). `settlement-times` reads `payment`. A row is a day of settlement: `payments`, `totalSeconds`, `medianSeconds`, `p95Seconds` and `longestSeconds` from approval to settlement of the `SETTLED` payments. `payables` reads `ledger_entry` and `ledger_line`. A row is a day with an entry on `MERCHANT_PAYABLES`: `change`, and `balance`, what is owed at the end of that day counted from the first entry, of every merchant or of the one asked for. `failed-payments` reads `payment`. A row is a merchant and a day of request with a `FAILED` payment: `payments`, `failed` and `failedAmount`. `by-domain` reads `ledger_entry` and `ledger_line`. A row is a day and a domain: `entries`, the entries recorded that day, and `amount`, the sum of their debits. The key of an entry and its accounts name its domain, and the first rule that matches wins: `opening:` is `OTHER`, the opening balances; `adjustment:`, or a line on `ADJUSTMENTS`, such as a direct top-up written off, is `ADJUSTMENT`; `direct-top-up-settlement:` is `BANK`; `payout:` is `PAYOUT`; `confirmed:`, `recovered:` and `not-paid:`, and a line on `RECHARGE_SUSPENSE`, which holds or releases the money of a top-up the bank answered for, are `BANK`, the answers of the bank to money already moved; `refund:` is `REFUND`; a line on `DIRECT_TOP_UP_CLEARING` is `TOP_UP`; `remittance-` ending in `-decrease`, the money taken from the sender, is `REMITTANCE`, and the other entries of a remittance, which pay the receiver or give the money back, are `BANK`; `payment-`, `hold:` or a line on `MERCHANT_PAYABLES` is `PAYMENT`; a debit of `BANK` with a line on `WALLET`, the top-up of a wallet from the bank under the request id of its caller, is `TOP_UP`; a debit of `WALLET` with a line on `BANK` or `BANK_TRANSFER_CLEARING`, the money a member takes out to the bank, is `WITHDRAWAL`; the rest is `OTHER`. So a top-up counts once in `TOP_UP`, as the entry that credits the wallet, however many times the bank was asked, and a remittance once in `REMITTANCE`. Decision [0156](decisions/archive/0.20.0/0156-the-report-by-domain-names-the-domain-of-an-entry-by-its-key-and-then-by-its-accounts.md).
- A report answers 503 `COPY_NOT_READY` while a copy it reads was never made, and 503 `READ_MODEL_NOT_ANSWERING` when ClickHouse does not answer within 15 seconds. A copy that is behind still answers, with `state` `BEHIND` and the failure in `copies`. Below the settlement manager `merchantId` is masked as in every other view. The values of a request reach ClickHouse as query parameters.
- Every 15 seconds payment-service reads the state of the copies and serves `jaypay_settlement_read_model_answers`, 1 when ClickHouse answered that read and 0 when it did not, and `jaypay_settlement_copy_age_seconds`, labelled `copy`, the age of each copy at that read, and `jaypay_settlement_copy_duration_seconds`, labelled `copy`, the seconds the last copy that succeeded took. Neither is served while ClickHouse does not answer. In `infra/docker/prometheus/alerts.yml`, `SettlementReadModelNotAnswering` fires once an instance has had no answer for 5 minutes, `SettlementCopyBehind` once a copy has been older than 300 seconds for 5 minutes, and `SettlementCopySlow` once a copy has taken more than 20 seconds of the minute between two copies for 5 minutes, which says that the table has outgrown a whole copy every minute, see decision 0088.

**Endpoints**

- `POST` and `GET /merchants/{merchantId}/webhook-endpoints`, `POST .../{endpointId}/disable`, `POST .../{endpointId}/rotate-signing-secret` and `GET .../{endpointId}/changes` manage the webhook endpoints of a merchant.

### DELETE `/merchants/{merchantId}/api-keys/{keyId}`

`DELETE /merchants/{merchantId}/api-keys/{keyId}` revokes a key.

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

`GET /checkout/sessions/{sessionId}` returns a session to its merchant.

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
| `paymentPublicId` | `string` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### GET `/merchants/{merchantId}`

`GET /merchants/{merchantId}` returns the fee rate and the status of a merchant to staff and to the merchant itself.

`GET /merchants/{merchantId}` returns `merchantId`, `feeRateBasisPoints` and `merchantStatus` of a merchant, with `businessNumber` and `admittedAt` of its [admission](#put-merchantsmerchantidadmission), or 404 `MERCHANT_NOT_FOUND` when the member was not admitted. `representativeName` is personal data: the answer has it only for the merchant itself on the customer site and for a named staff member, and leaves the field out for every other caller, also for an API key of the merchant. A merchant that is switched off also answers `suspendedAt`, `suspensionReasonCode` and `suspensionReason`, from the last change of its status to `SUSPENDED`, and the three are null while it is `ACTIVE`. They never name the staff member. `payoutAccount` says how far [the first payout account](flow-states.md#the-first-payout-account-of-a-merchant) of the merchant is, from the row of `first_payout_account`: `state` is `WAITING` while banking-service has not decided, `DESIGNATED` at the end, and `REFUSED` with `reason`, the error code banking-service refused the registered account with or `NO_FUNDING_ACCOUNT` of [the seed](#post-paymentpayout-accountsseed). A refused merchant [names its payout account itself](#put-merchantsmerchantidpayout-account). The field is left out for a merchant without a row, so every answer is as before while `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` was never on. It is read from the row and banking-service is not asked: the account itself is read at [banking-service](#get-bankingpayout-accountsmerchantid). Every answer with the record of a merchant has the same field, also the answer of an admission. `newPayoutAccountNeeded` says that nothing is paid out to the merchant until it [changes its payout account](#put-bankingpayout-accountsmerchantid): `accountId` is the payout account the bank refused a batch for or sent the money of one back from, and `since` is when the run of the batches first found it so. It is read from the row of `payout_batch_wait` that the last run of `pay-merchants-by-batch` kept with the reason [`NEW_ACCOUNT_NEEDED`](runbooks/payout-sender-cutover.md#why-a-merchant-waits) for the account it asked the ledger with, and money-service, which decided it, is not asked. So it is as old as the last run: a reader compares `accountId` with the `accountId` of [the payout account of now](#get-bankingpayout-accountsmerchantid), and it says nothing about another account. The field is left out when the merchant waits for nothing or for another reason, which is not a statement that the bank takes the account. Decision [0313](decisions/0313-a-first-payout-account-that-was-asked-is-confirmed-and-a-refused-payout-account-is-told.md).

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `admittedAt` | `instant` |
| `businessNumber` | `string` |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |
| `newPayoutAccountNeeded` | `object` |
| `payoutAccount` | `object` |
| `representativeName` | `string` |
| `suspendedAt` | `instant` |
| `suspensionReason` | `string` |
| `suspensionReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, HISTORY_STARTED` |

### GET `/merchants/{merchantId}/api-key-changes`

`GET /merchants/{merchantId}/api-key-changes` lists who created and revoked the keys of a merchant.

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

`GET /merchants/{merchantId}/api-keys` lists the keys of a merchant without the keys themselves, newest first, a page at a time.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `keys[].createdAt` | `instant` |
| `keys[].keyId` | `int64` |
| `keys[].prefix` | `string` |
| `keys[].revokedAt` | `instant` |
| `keys[].scopes` | `list of string` |
| `nextBefore` | `int64` |

### GET `/merchants/{merchantId}/changes`

`GET /merchants/{merchantId}/changes` lists the changes of the fee rate and the status of a merchant with their reasons, newest first, a page at a time.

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

`GET /merchants/{merchantId}/payments` lists the payments a merchant received, newest first, a page at a time.

For a prepared payout the payment stays `PAID` until the ledger proves the movement. A payment of a batch stays `PAID` until the ledger also confirmed every payment of the batch. A full return leaves `paymentStatus` as it is and adds `payoutReturned: true`: `SETTLED` when the payment was settled before, and `PAID` with `unpaidReason` `PAYOUT_UNCONFIRMED` when it was not. No later payout takes it. The original settlement time and gross payout remain in the summary. No bank number is exposed.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `from` | `instant` | no |
| `orderId` | `string` | no |
| `publicId` | `string` | no |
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
| `payments[].confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `payments[].fee` | `int64` |
| `payments[].feeRateBasisPoints` | `int32` |
| `payments[].orderId` | `string` |
| `payments[].paymentId` | `int64` |
| `payments[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payments[].payout` | `int64` |
| `payments[].publicId` | `string` |
| `payments[].refundableAmount` | `int64` |
| `payments[].refundedAmount` | `int64` |
| `payments[].requestId` | `string` |
| `payments[].requestedAt` | `instant` |
| `payments[].sweepAttempts` | `int32` |
| `payments[].payoutReturned` | `boolean` (only present for a verified return) |
| `payments[].unpaidReason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, ENTRY_NOT_POSTABLE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_CLOSED_WITHOUT_THE_BANK, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` |

### GET `/merchants/{merchantId}/payments/summary`

`GET /merchants/{merchantId}/payments/summary` sums the sales, fees, payouts and payouts not made of a merchant in a period.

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

`GET /merchants/{merchantId}/payouts` lists the payouts of a merchant, newest first, a page at a time.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64 or string` | no |
| `from` | `instant` | no |
| `size` | `int32` | no |
| `to` | `instant` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64 or string` |
| `payouts` | `list of object` |
| `payouts[].amount` | `int64` |
| `payouts[].answeredAt` | `instant` |
| `payouts[].bankAccountNumber` | `string` |
| `payouts[].bankName` | `string` |
| `payouts[].notPaidReason` | `one of PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_CLOSED_WITHOUT_THE_BANK, PAYOUT_REFUSED` |
| `payouts[].payments` | `list of object` |
| `payouts[].payments[].attempt` | `int32` |
| `payouts[].payments[].paymentId` | `int64` |
| `payouts[].payments[].publicId` | `string` |
| `payouts[].payoutDay` | `string` |
| `payouts[].payoutId` | `int64` |
| `payouts[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `payouts[].publicId` | `string` |
| `payouts[].refusalCode` | `string` |
| `payouts[].requestId` | `string` |
| `payouts[].requestedAt` | `instant` |
| `payouts[].returned` | `boolean` |

### GET `/merchants/{merchantId}/reconciliation`

`GET /merchants/{merchantId}/reconciliation` tells a merchant whether its payments reconcile.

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
| `refunds[].paymentPublicId` | `string` |
| `refunds[].publicId` | `string` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### GET `/merchants/{merchantId}/statement`

`GET /merchants/{merchantId}/statement` lists the sales and the refunds of a merchant in a period with their fees.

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

`GET /merchants/{merchantId}/statistics` answers the figures of the summary for each day, week or month of a period in a time zone, and their total.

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

`GET /merchants/{merchantId}/webhook-deliveries` and `POST .../{deliveryId}/resend` list and resend the webhook deliveries of a merchant, and `GET /settlement/webhook-deliveries` and `POST /settlement/webhook-deliveries/{deliveryId}/resend` those of every merchant for staff.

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

`GET /payment/checkout/{sessionId}` returns a session to the checkout screen.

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
| `paymentPublicId` | `string` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### GET `/payment/history/{membershipId}`

`GET /payment/history/{membershipId}` returns the payments a member made, a page at a time.

`GET /payment/history/{membershipId}` returns the payments the member made, newest first by the time of the request and then by `paymentId`. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.

It pages newest first: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, an opaque mark of the time and the `paymentId` of the last row, so payments of the same time page without a gap. It answers `payments` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `string` |
| `payments` | `list of object` |
| `payments[].approvedAt` | `instant` |
| `payments[].confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `payments[].fee` | `int64` |
| `payments[].feeRateBasisPoints` | `int32` |
| `payments[].franchiseId` | `string` |
| `payments[].paymentId` | `int64` |
| `payments[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payments[].payout` | `int64` |
| `payments[].publicId` | `string` |
| `payments[].requestId` | `string` |
| `payments[].requestMembershipId` | `string` |
| `payments[].requestPrice` | `int64` |
| `payments[].requestedAt` | `instant` |
| `payments[].sweepAttempts` | `int32` |

### GET `/payment/jobs`

`GET /payment/jobs` lists the scheduled jobs of payment-service: `check-payments-against-the-ledger`, the [check against the ledger](flow-states.md#check-of-the-payments-against-the-ledger), and `pay-merchants-by-batch`, the [payouts of the merchants by batch](flow-states.md#batches-of-the-payouts-in-payment-service), decision [0260](decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). `switchedOn` is only in a job that the configuration can switch off. `pay-merchants-by-batch` has it false without `PAYMENT_PREPARE_PAYOUTS`: its runs then follow the batches there are and pay no merchant. Each job is answered as by [`GET /payment/jobs/{name}`](#get-paymentjobsname). The Scheduled jobs page of the admin console reads it every 15 seconds, and shows the jobs of the services that answered when another did not.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `jobs` | `list of object` |
| `jobs[].lastRun` | `object, null` |
| `jobs[].lastRun.endedAt` | `instant` |
| `jobs[].lastRun.failure` | `string` |
| `jobs[].lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `jobs[].lastRun.runId` | `int64` |
| `jobs[].lastRun.startedAt` | `instant` |
| `jobs[].lastRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].lastRun.stopped` | `boolean` |
| `jobs[].name` | `string` |
| `jobs[].nextSlotAt` | `instant` |
| `jobs[].offsetSeconds` | `int64` |
| `jobs[].openRun` | `object, null` |
| `jobs[].openRun.leasedBy` | `string` |
| `jobs[].openRun.leasedUntil` | `instant` |
| `jobs[].openRun.movedAt` | `instant` |
| `jobs[].openRun.runId` | `int64` |
| `jobs[].openRun.startedAt` | `instant` |
| `jobs[].openRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].openRun.stopAskedByChange` | `int64` |
| `jobs[].overdueSlotAt` | `instant, null` |
| `jobs[].paused` | `object, null` |
| `jobs[].paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].paused.changeId` | `int64` |
| `jobs[].paused.changedAt` | `instant` |
| `jobs[].paused.pausedUntil` | `instant` |
| `jobs[].paused.reason` | `string` |
| `jobs[].paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].paused.reference` | `string` |
| `jobs[].paused.requestKey` | `string` |
| `jobs[].paused.staff` | `string` |
| `jobs[].paused.withdrewChange` | `int64` |
| `jobs[].periodSeconds` | `int64` |
| `jobs[].readAt` | `instant` |
| `jobs[].runAsked` | `object, null` |
| `jobs[].runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].runAsked.changeId` | `int64` |
| `jobs[].runAsked.changedAt` | `instant` |
| `jobs[].runAsked.pausedUntil` | `instant` |
| `jobs[].runAsked.reason` | `string` |
| `jobs[].runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].runAsked.reference` | `string` |
| `jobs[].runAsked.requestKey` | `string` |
| `jobs[].runAsked.staff` | `string` |
| `jobs[].runAsked.withdrewChange` | `int64` |
| `jobs[].states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |
| `jobs[].switchedOn` | `boolean` |

### GET `/payment/jobs/{name}`

`GET /payment/jobs/{name}` answers one scheduled job with what it does at `readAt`, the clock of the database, read in one snapshot. Nothing of it is stored as a state. `periodSeconds` and `offsetSeconds` are its schedule: one run starts in each period of the clock, at the first look after the offset, and `nextSlotAt` is when the next period begins.

`states` holds `PAUSED` while a pause is in force, with the change in `paused`, and beside it at most one of the others. With an open run, `openRun`: `STOPPING` when a pause asked it to stop, `stopAskedByChange`, else `RUNNING` while an instance holds its lease, else `STALLED` when it did not move for 600 seconds, else `WAITING`. Without one: `RUN_ASKED` when a staff member asked for a run that has not begun, with the change in `runAsked`, else `IDLE` when the job is not paused and not overdue. `OVERDUE` stands, also beside `RUN_ASKED`, when the job is not paused, the run before started before the slot of now, and that slot began 600 seconds ago or longer, or half of `periodSeconds` ago when that is less. `overdueSlotAt` is when that slot began, and null otherwise. A job that never ran is not overdue, and neither is a slot in which a pause or a run ended, because a start in that slot may have been turned away. `lastRun` is the run that ended last, also while another is open, and null before the first: `result` is `PASS`, `MISMATCH` or `INCOMPLETE` for a check against the ledger and `DONE`, `STOPPED` or `FAILED` for the deletion of money-query-service, `stopped` says that a pause or the end of its process cut the run, and `failure` holds what failed and is null unless `result` is `FAILED`. `STALLED` and `OVERDUE` are words for a reader and nothing acts on them. `STOPPING` stays until the run ended, also after a resume. `staff` of a change is null for a caller that is not the admin console.

It answers 404 `JOB_NOT_FOUND` for a name payment-service runs no job under.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `lastRun` | `object, null` |
| `lastRun.endedAt` | `instant` |
| `lastRun.failure` | `string` |
| `lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `lastRun.runId` | `int64` |
| `lastRun.startedAt` | `instant` |
| `lastRun.startedBy` | `one of TIMER, STAFF` |
| `lastRun.stopped` | `boolean` |
| `name` | `string` |
| `nextSlotAt` | `instant` |
| `offsetSeconds` | `int64` |
| `openRun` | `object, null` |
| `openRun.leasedBy` | `string` |
| `openRun.leasedUntil` | `instant` |
| `openRun.movedAt` | `instant` |
| `openRun.runId` | `int64` |
| `openRun.startedAt` | `instant` |
| `openRun.startedBy` | `one of TIMER, STAFF` |
| `openRun.stopAskedByChange` | `int64` |
| `overdueSlotAt` | `instant, null` |
| `paused` | `object, null` |
| `paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `paused.changeId` | `int64` |
| `paused.changedAt` | `instant` |
| `paused.pausedUntil` | `instant` |
| `paused.reason` | `string` |
| `paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `paused.reference` | `string` |
| `paused.requestKey` | `string` |
| `paused.staff` | `string` |
| `paused.withdrewChange` | `int64` |
| `periodSeconds` | `int64` |
| `readAt` | `instant` |
| `runAsked` | `object, null` |
| `runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `runAsked.changeId` | `int64` |
| `runAsked.changedAt` | `instant` |
| `runAsked.pausedUntil` | `instant` |
| `runAsked.reason` | `string` |
| `runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `runAsked.reference` | `string` |
| `runAsked.requestKey` | `string` |
| `runAsked.staff` | `string` |
| `runAsked.withdrewChange` | `int64` |
| `states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |
| `switchedOn` | `boolean` |

### GET `/payment/jobs/{name}/changes`

`GET /payment/jobs/{name}/changes` lists what staff did to the job, newest first: every `PAUSE`, `RESUME` and `RUN_NOW` with the reason, the reference, the key of the request and the time. `pausedUntil` is set on a `PAUSE`, and `withdrewChange` on a `PAUSE` that withdrew a run that was asked for. `staff` is null for a caller that is not the admin console. A request that was refused keeps no change. It answers 404 `JOB_NOT_FOUND` and 400 `INVALID_PAGE`.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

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
| `changes[].action` | `one of PAUSE, RESUME, RUN_NOW` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].pausedUntil` | `instant` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].requestKey` | `string` |
| `changes[].staff` | `string` |
| `changes[].withdrewChange` | `int64` |
| `nextBefore` | `int64` |

### GET `/payment/ledger-findings`

`GET /payment/ledger-findings` lists what the [check of the payments against the ledger](flow-states.md#check-of-the-payments-against-the-ledger) found, newest first, a page at a time. `state=open`, the default, lists what `PaymentsDifferFromTheLedger`, `FailedPaymentWasDebited` and `RefundDiffersFromTheLedger` count, `accepted` what a person accepted and that still shows the same, `not-compared` the payments and refunds a pass could not compare, `still-open` the payments and refunds that had not ended, and `all` every finding, the cleared ones too. Another `state` answers 400 `INVALID_STATE`.

A finding names a payment, a refund with its payment, or an entry of the journal. `refundId` is null for every finding that is not of one refund, also for `REFUNDS_OVER_THE_PAYMENT`, which is of all refunds of the payment. A refund can have two findings at once, `ENTRY_OF_A_REFUND_NOT_MADE` and `REFUND_DIFFERS`. A payment can have one about its debit and one about its payout at once, `PAYOUT_WITHOUT_AN_ENTRY`, `ENTRY_OF_A_PAYOUT_NOT_MADE` or `PAYOUT_DIFFERS`. The `state` of a `REFUND_NOT_COMPARED` is `NOT_COMPARED` and that of a `REFUND_STILL_OPEN` is `STILL_OPEN`. A `REFUND_ENTRY_WITHOUT_A_REFUND` always has the key of its entry in `entryKey`, and `refundId` and `paymentId` too when the key is `refund:<paymentId>:<refundId>`. `paymentId` is null for a finding of an entry whose key no payment or no refund can have, a `DEBIT_WITHOUT_A_PAYMENT` or a `REFUND_ENTRY_WITHOUT_A_REFUND`. An entry with the key of a payout that names no payment is a `DEBIT_WITHOUT_A_PAYMENT` too, and its `paymentService` says that the ledger gives no payout this key. Such a finding has an `entryKey` and a `postingXid`, the transaction that posted the entry. `postingXid` is null for every other finding, and so is `entryKey` but for the case above. `paymentService` and `ledger` are what each side showed when a pass last saw the finding. `lastAction` is the newest action on the finding and null when there is none, and names `staff` only to the admin console. A finding whose `state` is `OPEN` although its `lastAction` is an `ACCEPT` shows something else than what was accepted, which `lastAction` holds.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `state` | `one of open, accepted, not-compared, still-open, all` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `findings` | `list of object` |
| `findings[].clearedAt` | `instant` |
| `findings[].clearedPassId` | `int64` |
| `findings[].entryKey` | `string` |
| `findings[].findingId` | `int64` |
| `findings[].firstPassId` | `int64` |
| `findings[].firstSeenAt` | `instant` |
| `findings[].kind` | `one of PAYMENT_WITHOUT_A_DEBIT, DEBIT_OF_A_FAILED_PAYMENT, DEBIT_DIFFERS, DEBIT_WITHOUT_A_PAYMENT, LEDGER_EVIDENCE_BROKEN, REFUND_WITHOUT_AN_ENTRY, ENTRY_OF_A_REFUND_NOT_MADE, REFUND_DIFFERS, REFUND_ENTRY_WITHOUT_A_REFUND, REFUNDS_OVER_THE_PAYMENT, REFUND_EVIDENCE_BROKEN, PAYOUT_WITHOUT_AN_ENTRY, ENTRY_OF_A_PAYOUT_NOT_MADE, PAYOUT_DIFFERS, STILL_OPEN, NOT_COMPARED, REFUND_STILL_OPEN, REFUND_NOT_COMPARED` |
| `findings[].lastAction` | `object, null` |
| `findings[].lastAction.actedAt` | `instant` |
| `findings[].lastAction.actionId` | `int64` |
| `findings[].lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `findings[].lastAction.ledger` | `string` |
| `findings[].lastAction.paymentService` | `string` |
| `findings[].lastAction.reason` | `string` |
| `findings[].lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `findings[].lastAction.reference` | `string` |
| `findings[].lastAction.staff` | `string` |
| `findings[].lastPassId` | `int64` |
| `findings[].lastSeenAt` | `instant` |
| `findings[].ledger` | `string` |
| `findings[].passesSeen` | `int64` |
| `findings[].paymentId` | `int64` |
| `findings[].paymentService` | `string` |
| `findings[].postingXid` | `string` |
| `findings[].refundId` | `int64` |
| `findings[].state` | `one of OPEN, ACCEPTED, NOT_COMPARED, STILL_OPEN, CLEARED` |
| `nextBefore` | `int64` |

### GET `/payment/ledger-findings/{findingId}/actions`

`GET /payment/ledger-findings/{findingId}/actions` lists every action on a finding, newest first, and names the staff member only to the admin console. An `ACCEPT` holds the `paymentService` and the `ledger` it accepted, a `WITHDRAW` neither. An id no finding has answers 404 `FINDING_NOT_FOUND`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `actions` | `list of object` |
| `actions[].actedAt` | `instant` |
| `actions[].actionId` | `int64` |
| `actions[].action` | `one of ACCEPT, WITHDRAW` |
| `actions[].ledger` | `string` |
| `actions[].paymentService` | `string` |
| `actions[].reason` | `string` |
| `actions[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `actions[].reference` | `string` |
| `actions[].staff` | `string` |
| `nextBefore` | `int64` |

### GET `/payment/ledger-passes`

`GET /payment/ledger-passes` lists the passes of that check, newest first, with what each read and counted. An empty list of findings says nothing about the ledger unless a pass ended as `PASS` here, and the Payment ledger check page of the admin console says which of the two it is and what the pass read. `result`, `findings` and `endedAt` are null while a pass runs. `findings` and `result` count an accepted finding like any other.

From 0.23.0 a pass reads the new entries of the journal, the listed top-ups and the open findings ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). `entriesFrom` is the place its walk started from and `entriesUntil` the end the ledger told, both transaction ids as text and null until the walk has them, or when the pass had no place to walk from. `walked` says that the walk reached that end and moved the place. `entriesNotAsked` is how many open `ENTRY_WITHOUT_A_TOP_UP` the pass could not ask the ledger about. `movedByAnotherBuild` says that a build that does not know these fields, such as 0.22.0, moved the pass, which then ends `INCOMPLETE`. `walkVerified` is true only on a pass that ended and showed everything it was to show, and false while a pass runs. `entriesWalked` counts the entries the walk read and `topUpsRead` the top-ups the pass compared, so both are small beside the journal and the top-ups of wallet-service.

A pass speaks only for what it read, not for every payment: the payments after `compareFrom` up to `comparedTo`, of the ones up to `compareUntil` it set out to read, the refunds after `refundCompareFrom` up to `refundComparedTo` in the same way, the payments, refunds and entries that earlier passes left with an open finding, and the entries of the journal from `walkFrom` up to `walkUntil`. A `compareFrom` of 0 begins with the first payment and a null `walkFrom` with the first entry. The places of the walk are transaction ids of the ledger, sent as strings. `paymentEntries` and `refundEntries` are how many of the `entriesRead` were of a payment and of a refund.

A pass with a `lapId` also read old payments and refunds again, since `lapReadSince`, and counts them in `paymentsRead` and `refundsRead` like the others. The counters count reads: an old payment with an open finding is read when the pass looks back and again by the lap, and counts twice. The other fields that begin with `lap` are the lap as it is at the time of the answer and not as that pass left it: the payments up to `lapPaymentsReadTo` of those up to `lapPaymentsUntil`, then the refunds up to `lapRefundsReadTo` of those up to `lapRefundsUntil`, were read since `lapStartedAt`. `lapEndedAt` is set once both bounds are reached, and `lapHeldBy` says why the lap stands still. All of them are null for a pass that read no old payment.

`startedBy` says whether the timer or a staff member started the pass, `TIMER` or `STAFF`, and `askedByChange` names the request to run, a change of [`GET /payment/jobs/{name}/changes`](#get-paymentjobsnamechanges). `stopAskedByChange` names the pause that asked the pass to stop, also while it still runs, and `stopped` is true once such a pass ended `INCOMPLETE`.

A pass that is `INCOMPLETE` says why: `stopped`, a [pause of the check](flow-states.md#check-of-the-payments-against-the-ledger) asked the pass to stop, `gaveUp`, the ledger was silent too long and no pause asked, `notCompared` or `refundsNotCompared` above 0, `walked` false, with the reason in `walkStoppedBy`, `ledgerWentBack`, `entriesNotAsked` above 0, or `walkUntil` equal to `walkFrom`, the walk was held back since `walkBoundSince`. `entriesWithoutATransactionId` says that the journal has entries of before 0.21.0 that the walk does not see, and does not keep a pass from `PASS`.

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
| `passes` | `list of object` |
| `passes[].askedByChange` | `int64` |
| `passes[].asksFailed` | `int32` |
| `passes[].comparedTo` | `int64` |
| `passes[].compareFrom` | `int64` |
| `passes[].compareUntil` | `int64` |
| `passes[].differing` | `int64` |
| `passes[].endedAt` | `instant` |
| `passes[].entriesNotAsked` | `int64` |
| `passes[].entriesRead` | `int64` |
| `passes[].entriesWithoutATransactionId` | `boolean` |
| `passes[].findings` | `int64` |
| `passes[].gaveUp` | `boolean` |
| `passes[].lapEndedAt` | `instant` |
| `passes[].lapHeldBy` | `string` |
| `passes[].lapId` | `int64` |
| `passes[].lapMovedAt` | `instant` |
| `passes[].lapPaymentsReadTo` | `int64` |
| `passes[].lapPaymentsUntil` | `int64` |
| `passes[].lapReadSince` | `instant` |
| `passes[].lapRefundsReadTo` | `int64` |
| `passes[].lapRefundsUntil` | `int64` |
| `passes[].lapStartedAt` | `instant` |
| `passes[].leasedBy` | `string` |
| `passes[].leasedUntil` | `instant` |
| `passes[].ledgerWentBack` | `boolean` |
| `passes[].matched` | `int64` |
| `passes[].movedAt` | `instant` |
| `passes[].notCompared` | `int64` |
| `passes[].passId` | `int64` |
| `passes[].paymentEntries` | `int64` |
| `passes[].paymentsRead` | `int64` |
| `passes[].phase` | `one of WALKING, LOOKING_AT_ENTRIES, LOOKING_BACK, COMPARING, LOOKING_AGAIN, LOOKING_BACK_AT_REFUNDS, COMPARING_REFUNDS, LOOKING_AGAIN_AT_REFUNDS, ENDED` |
| `passes[].refundComparedTo` | `int64` |
| `passes[].refundCompareFrom` | `int64` |
| `passes[].refundCompareUntil` | `int64` |
| `passes[].refundEntries` | `int64` |
| `passes[].refundsDiffering` | `int64` |
| `passes[].refundsMatched` | `int64` |
| `passes[].refundsNotCompared` | `int64` |
| `passes[].refundsOpen` | `int64` |
| `passes[].refundsRead` | `int64` |
| `passes[].result` | `one of PASS, MISMATCH, INCOMPLETE` |
| `passes[].startedAt` | `instant` |
| `passes[].startedBy` | `one of TIMER, STAFF` |
| `passes[].stillOpen` | `int64` |
| `passes[].stopAskedByChange` | `int64` |
| `passes[].stopped` | `boolean` |
| `passes[].walkAfter` | `string` |
| `passes[].walkBoundSince` | `instant` |
| `passes[].walked` | `boolean` |
| `passes[].walkFrom` | `string` |
| `passes[].walkStoppedBy` | `string` |
| `passes[].walkUntil` | `string` |

### GET `/payment/normal-status`

`GET /payment/normal-status` returns the paid payments that wait for settlement.

`GET /payment/normal-status` returns the `PAID` payments that wait for settlement, without those of a merchant whose record is not `ACTIVE`, the same list the settlement reads, so no payout goes to a switched-off merchant. A payment whose merchant has no record is listed. Switched on again, the merchant's payments are listed again.

It pages as every queue of work does, by `requestedAt` and then `paymentId`, the oldest first so the payment that waited longest is on the first page: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last payment. It answers `nextAfter`, null on the last page, and `total`, the payments of the whole queue. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `payments` | `list of object` |
| `payments[].approvedAt` | `instant` |
| `payments[].confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `payments[].fee` | `int64` |
| `payments[].feeRateBasisPoints` | `int32` |
| `payments[].franchiseId` | `string` |
| `payments[].paymentId` | `int64` |
| `payments[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payments[].payout` | `int64` |
| `payments[].publicId` | `string` |
| `payments[].requestId` | `string` |
| `payments[].requestMembershipId` | `string` |
| `payments[].requestPrice` | `int64` |
| `payments[].requestedAt` | `instant` |
| `payments[].sweepAttempts` | `int32` |
| `total` | `int64` |

### GET `/payment/old-payouts/closure`

`GET /payment/old-payouts/closure` says whether the old way of paying a merchant is closed on both sides, by whom and when, and which side is left, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). It changes nothing: it reads [the ledger](#get-ledgerpayoutssingle-grant-closure) and [banking-service](#get-bankingold-payout-senderclosure). Only for the staff, or 403 `OLD_PAYOUT_CLOSURE_ONLY_FOR_STAFF`. The admin console routes it for the role `admin`.

- `ledger.state` and `banking.state` are `CLOSED`, `OPEN` or `NOT_READ`, the last when that service did not answer. With `CLOSED` come the values of the row of that side, `refused`, what was turned away since, and `lastRefusedAt`.
- `remaining` lists `LEDGER` and `BANKING` for each side that is not `CLOSED`, a side that was not read too. `closed` is true only when it is empty.
- `payoutsStoppedByTheStaff` is what the ledger says about the stop of every payout, and null when the ledger was not read.
- `remaining` with `BANKING` alone means that [the closure](#post-paymentold-payoutsclosure) stopped half way: send it again.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `banking` | `object` |
| `banking.closedAt` | `instant` |
| `banking.reasonCode` | `string` |
| `banking.reference` | `string or null` |
| `banking.service` | `string` |
| `banking.staff` | `string` |
| `banking.lastRefusedAt` | `instant or null` |
| `banking.refused` | `int64` |
| `banking.state` | `one of CLOSED, OPEN, NOT_READ` |
| `closed` | `boolean` |
| `ledger` | `object` |
| `ledger.closedAt` | `instant` |
| `ledger.reasonCode` | `string` |
| `ledger.reference` | `string or null` |
| `ledger.service` | `string` |
| `ledger.staff` | `string` |
| `ledger.lastRefusedAt` | `instant or null` |
| `ledger.refused` | `int64` |
| `ledger.state` | `one of CLOSED, OPEN, NOT_READ` |
| `payoutsStoppedByTheStaff` | `boolean or null` |
| `remaining` | `list of string` |

### GET `/payment/old-payouts/forecast`

`GET /payment/old-payouts/forecast?days=<n>` says for each merchant how many payments would wait for one batch after the payouts were stopped for `days` days, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073), by the number of the merchant. It changes nothing and asks no other service. Only for the staff, or 403 `OLD_PAYOUT_FORECAST_ONLY_FOR_STAFF`. The admin console routes it for the role `admin`. When the database could not be read the answer is 503. The reason for the way it counts is in decision [0308](decisions/0308-the-forecast-of-a-merchant-adds-its-busiest-day-for-each-day-of-the-stop.md).

- `days` is required, once, 1 to 31 calendar days, or 400 `INVALID_FORECAST_DAYS`. `size` is 1 to 200, 50 when it is not sent, and `after` the `nextAfter` of the page before, or 400 `INVALID_QUEUE_PAGE`.
- A merchant is in it when it has a payment that is `PAID`, or one that is `SETTLED` and was approved in the last 28 days of the business zone.
- `waiting` is every payment of the merchant that is `PAID` now, with `payments`, their number, and `amount`, the money they would send.
- `busiestDay` is the day among the last 28 and today on which most of its payments that are `PAID` or `SETTLED` now were approved.
- `forecast` is `waiting` plus `busiestDay` for each of the `days`. `overABatch` is true when it has more than `mostPaymentsOfABatch` payments, the 10,000 one batch takes. Such a merchant would get no batch after the stop.
- `counts` counts the merchants of this page and those of them that are over a batch.

Response body: `object`

| Field | Type |
| --- | --- |
| `counts` | `object` |
| `days` | `integer` |
| `merchants` | `array` |
| `merchants[].busiestDay` | `object` |
| `merchants[].forecast` | `object` |
| `merchants[].merchantId` | `string` |
| `merchants[].overABatch` | `boolean` |
| `merchants[].waiting` | `object` |
| `mostPaymentsOfABatch` | `integer` |
| `nextAfter` | `string or null` |

### GET `/payment/old-payouts/preview`

`GET /payment/old-payouts/preview` says for each merchant what the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) would do with its payouts of the old sender, the one that sends one transfer for each payment, by the number of the merchant. It changes nothing and asks no other service. Only for the staff, or 403 `OLD_PAYOUT_PREVIEW_ONLY_FOR_STAFF`. The admin console routes it for the role `admin`. When the database could not be read the answer is 503.

- A payment is in it when it has no row of `payout_preparation` and either is `PAID` with a payout amount, or has an attempt that proves nothing, whatever the state of the payment. A merchant without such a payment is not listed.
- `size` is 1 to 200, 50 when it is not sent, and `after` the `nextAfter` of the page before, or 400 `INVALID_QUEUE_PAGE`.
- `merchants[].payments` has one entry for each [verdict](flow-states.md#the-verdict-on-a-payout-of-the-old-sender) the merchant has a payment of, with `payments`, their number, and `amount`, the money they would send. `stopsTheCutover` is true when one of them is `ATTEMPT_NOT_PROVED` or `MOVED_MORE_THAN_ONCE`.
- `counts` counts the payments of this page by verdict.
- The verdict is from the rows of payment-service alone. `TO_HAND_OVER` and `TO_ASK_THE_LEDGER` are decided for good only after the closure, against the ledger and the bank.

Response body: `object`

| Field | Type |
| --- | --- |
| `counts` | `object` |
| `merchants` | `array` |
| `merchants[].merchantId` | `string` |
| `merchants[].payments` | `object` |
| `merchants[].stopsTheCutover` | `boolean` |
| `nextAfter` | `string or null` |

### GET `/payment/payout-accounts/preview`

`GET /payment/payout-accounts/preview` says for each admitted merchant whether it can be given a [payout account](#post-bankingpayout-accountsmerchantiddesignationpreview) from its current funding account, by the number of the merchant. It changes nothing. Only for the staff, or 403 `PAYOUT_ACCOUNT_PREVIEW_ONLY_FOR_STAFF`. The admin console routes it for the role `admin`. A merchant that was not admitted is not in it, because it is neither paid nor moved.

- `size` is 1 to 200, 50 when it is not sent, and `after` the `nextAfter` of the page before, or 400 `INVALID_QUEUE_PAGE`.
- `counts` counts the merchants of this page by `outcome`. The counts of all pages together are the counts of all merchants.
- banking-service is asked for one merchant after another. When it does not answer for one, the page is 503 `PAYOUT_ACCOUNT_PREVIEW_INCOMPLETE` and counts nobody, so a merchant nobody asked about is not counted as one that cannot be moved. This is also the answer while `BANKING_PAYOUT_ACCOUNTS` is off.

Response body: `object`

| Field | Type |
| --- | --- |
| `counts` | `object` |
| `merchants` | `array` |
| `merchants[].accountRegistration` | `string or null` |
| `merchants[].merchantId` | `string` |
| `merchants[].outcome` | `string` |
| `nextAfter` | `string or null` |

### GET `/payment/payout-progress/batches`

`GET /payment/payout-progress/batches?batchId=<id>&batchId=<id>` answers how far the settlement of the batches it is asked for is, 1 to 200 of them, otherwise 400 `INVALID_BATCHES_ASKED`. The Payout batches page asks it for the batches that [money-service listed](#get-ledgerpayout-progressbatches), and every staff role may read it. A batch that payment-service does not know, as one that no run read yet, is left out of the answer. The counts are those of the row of the batch. When the database could not be read the answer is 503.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `batchId` | `list of string` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `batches` | `list of object` |
| `batches[].batchId` | `string` |
| `batches[].concludedAt` | `instant, null` |
| `batches[].linkedAt` | `instant, null` |
| `batches[].linkedPayments` | `int64` |
| `batches[].outcome` | `one of MOVED, REFUSED, CANCELLED` |
| `batches[].payments` | `int64` |
| `batches[].returnNumber` | `string, null` |
| `batches[].returnToldAt` | `instant, null` |
| `batches[].settledAt` | `instant, null` |
| `batches[].settledPayments` | `int64` |

### GET `/payment/payout-progress/waits`

`GET /payment/payout-progress/waits` lists the merchants that have something to be paid and were not paid in the last run of `pay-merchants-by-batch`, the one that waits longest first, with the [reason](runbooks/payout-sender-cutover.md#why-a-merchant-waits). It has the reasons of money-service too. Every staff role may read it, and it is there with the payouts by batch switched off, which `paysByBatch` says. The stop of every merchant writes no wait.

`size` is 1 to 200 and 50 when it is not sent, and `after` is the `nextAfter` of the page before. `stuck=true` leaves out `BATCH_BEING_MADE`, the one reason that is no hindrance, and another value answers 400 `INVALID_WAITS_ASKED`. `amount` is what the merchant was owed when the run looked at `notedAt`, and `waitsFor` the batch it waits for. A reader has to take a reason it does not know. When the database could not be read the answer is 503.

Query parameters:

| Parameter | Type | Required |
| --- | --- | --- |
| `stuck` | `boolean` | no |
| `size` | `int32` | no |
| `after` | `string` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string, null` |
| `paysByBatch` | `boolean` |
| `waits` | `list of object` |
| `waits[].amount` | `int64` |
| `waits[].merchantId` | `string` |
| `waits[].notedAt` | `instant` |
| `waits[].reason` | `one of PAYOUTS_NOT_RECORDED, HOLIDAYS_NOT_LISTED, ACCOUNT_NOT_REGISTERED, ACCOUNT_NOT_ANSWERED, LEDGER_NOT_ANSWERED, BALANCE_NEGATIVE, BLOCKED, OPEN_BATCH, BATCH_BEING_MADE, DRAFT_STOPPED, HELD_BY_EVIDENCE, LAST_BATCH_UNFINISHED, OF_ANOTHER_INCARNATION, TOO_MANY_PAYMENTS, NEW_ACCOUNT_NEEDED, RETURN_NOT_ON_THE_STATEMENT, OWES_MORE, LIMIT_NOT_APPROVED, OVER_THE_MAXIMUM` |
| `waits[].since` | `instant` |
| `waits[].stuck` | `boolean` |
| `waits[].waitsFor` | `string, null` |

### GET `/payment/reviews`

`GET /payment/reviews` lists the payments the sweep gave up on, the `REQUESTED` ones that used all their sweeps, oldest first, each with `paymentId`, `publicId`, `requestId`, `requestMembershipId`, `franchiseId`, `amount`, `state`, `requestedAt`, `ageSeconds`, `attempts` and `lastError`. `lastError` says that the debit is not confirmed, or, when the last action of a staff member on the payment is a close, that the close did not finish.

It pages as every queue of work does, by `requestedAt` and then `paymentId`, the oldest first so the payment that waited longest is on the first page: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last payment. It answers `reviews`, `nextAfter`, null on the last page, and `total`, the payments of the whole queue. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `reviews` | `list of object` |
| `reviews[].ageSeconds` | `int64` |
| `reviews[].amount` | `int64` |
| `reviews[].attempts` | `int32` |
| `reviews[].franchiseId` | `string` |
| `reviews[].lastError` | `string` |
| `reviews[].paymentId` | `int64` |
| `reviews[].publicId` | `string` |
| `reviews[].requestId` | `string` |
| `reviews[].requestMembershipId` | `string` |
| `reviews[].requestedAt` | `instant` |
| `reviews[].state` | `one of REQUESTED` |
| `total` | `int64` |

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
| `refunds[].ledgerDefectAt` | `instant` |
| `refunds[].feeBack` | `int64` |
| `refunds[].ledgerEntryKey` | `string` |
| `refunds[].memo` | `string` |
| `refunds[].merchantId` | `string` |
| `refunds[].merchantShare` | `int64` |
| `refunds[].orderId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].paymentPublicId` | `string` |
| `refunds[].publicId` | `string` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### GET `/settlement/payout-authority`

`GET /settlement/payout-authority` answers who holds the authority over the stops of the payouts, what its handover to money-service kept and which effects of a payout have not reported back. The gateway routes it on the settlement site, in the view `payout-stop`, to the role `settlement-admin` alone: a staff member below it or outside the groups of the view answers 403 `VIEW_NOT_OPEN`, and a service inside the network, which every other route of the settlement site answers, answers 403 `HANDOVER_NEEDS_AN_ADMIN`. The realm of the staff defines the role and gives it to no account: an admin of the realm gives it to the person who has to read this and takes it back afterwards. `authority` is `MONEY` once this service follows the payout control of money-service, and it never goes back. It is `LEGACY` while no control is adopted, and in a database that was not handed over, and `CUTOVER` when 0.21.0 paused a handover beside this release. No request of this release changes it, see [the handover of the payout authority](runbooks/payout-authority-cutover.md). `newEffectsAdmitted` is true in `MONEY` alone: in `LEGACY` and `CUTOVER` this release asks for no ledger entry of a payout and sends no payout to the bank. `openPermits` lists the ledger entries and the bank sends that were permitted and have not reported back, and `drained` is true when there is none. `cutover` is the pause of the handover with the stops that were open at it, without stops for a control that a new database adopted, and `null` in `LEGACY`. `activation` names the control this service follows, `null` before `MONEY`. Its `incarnation` is replaced by [`POST /settlement/payout-authority/adoption`](#post-settlementpayout-authorityadoption) alone, after the database of money-service was restored.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `activation.activatedAt` | `instant` |
| `activation.activationKey` | `string` |
| `activation.activationRevision` | `int64` |
| `activation.cutoverId` | `string` |
| `activation.environment` | `string` |
| `activation.evidenceMaxAgeSeconds` | `int32` |
| `activation.incarnation` | `string` |
| `activation.runId` | `int64` |
| `activation.sourceDigest` | `string` |
| `authority` | `one of LEGACY, CUTOVER, MONEY` |
| `cutover.cutoverId` | `string` |
| `cutover.environment` | `string` |
| `cutover.heldBy` | `string` |
| `cutover.pausedAt` | `instant` |
| `cutover.pausedBy` | `string` |
| `cutover.sourceDigest` | `string` |
| `cutover.stops[].cause` | `one of LEDGER_DOES_NOT_RECONCILE, STAFF` |
| `cutover.stops[].commandKey` | `string` |
| `cutover.stops[].merchantId` | `string` |
| `cutover.stops[].reason` | `string` |
| `cutover.stops[].reasonCode` | `string` |
| `cutover.stops[].reference` | `string` |
| `cutover.stops[].stopId` | `int64` |
| `cutover.stops[].stoppedAt` | `instant` |
| `cutover.stops[].stoppedBy` | `string` |
| `drained` | `boolean` |
| `newEffectsAdmitted` | `boolean` |
| `openPermits[].effect` | `one of LEDGER_ENTRY, BANK_SEND` |
| `openPermits[].executor` | `string` |
| `openPermits[].openedAt` | `instant` |
| `openPermits[].paymentId` | `int64` |
| `openPermits[].permitId` | `int64` |
| `openPermits[].requestId` | `string` |

### GET `/settlement/approvals`

It pages newest first: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, the `approvalId` of the last row. It answers `approvals` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `approvals` | `list of object` |
| `approvals[].action` | `string` |
| `approvals[].amount` | `int64` |
| `approvals[].approvalId` | `int64` |
| `approvals[].decisions` | `list of object` |
| `approvals[].decisions[].decidedAt` | `instant` |
| `approvals[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `approvals[].decisions[].reason` | `string` |
| `approvals[].decisions[].reasonCode` | `string` |
| `approvals[].decisions[].reference` | `string` |
| `approvals[].decisions[].staff` | `string` |
| `approvals[].detail` | `object` |
| `approvals[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `approvals[].outcome` | `string` |
| `approvals[].reason` | `string` |
| `approvals[].reasonCode` | `string` |
| `approvals[].reference` | `string` |
| `approvals[].requestedAt` | `instant` |
| `approvals[].requestedBy` | `string` |
| `approvals[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `approvals[].subject` | `string` |
| `approvals[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |
| `nextBefore` | `int64` |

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

`GET /settlement/merchant-reconciliation` lists the open mismatches between the payments of a merchant and the ledger.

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

`GET /settlement/merchant-reconciliation/schedule/changes` lists the changes of the schedule newest first, by `changedAt` and then by the order they were recorded in: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, an opaque mark of the time and the id of the last change. It answers `{"changes":[…],"nextBefore":…}`, `nextBefore` null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `changes[].changedAt` | `instant` |
| `changes[].everySecondsAfter` | `int64` |
| `changes[].everySecondsBefore` | `int64` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].staff` | `string` |
| `nextBefore` | `string` |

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

`GET /settlement/payout-stop` returns what keeps new payouts from starting, read from [`GET /ledger/payout-control`](#get-ledgerpayout-control). `stopped` is true when a block of every payout is open, and the other fields are those of that block, the one of staff first, with `blockId`. `stopId` and the five fields of a lift are always null. `control` holds what was read, `incarnation`, `revision`, when the evidence of the ledger was read and the age it may have, and every open block, also those of one merchant. When money-service did not answer, answered in a form that is not read, does not enforce the control or holds another incarnation than the one activated, or while this service adopted no control, see [the states](flow-states.md#settlement-and-payout), `control.read` is false, `stopped` is true and `newPayoutsStart` is false, and no payout starts. `newPayoutsStart` is true only when money-service would take a new payout entry by what was read: the control was read, no block of every payout is open, no scheduled reconciliation is past its deadline, `control.runsPastTheirDeadline`, and the evidence is not older than it may be. Otherwise `newPayoutsHeldBy` names the first of them that holds, `CONTROL_NOT_READ`, `BLOCK`, `RUN_PAST_ITS_DEADLINE` or `EVIDENCE_TOO_OLD`. It is a reading for the page: money-service decides on each payout entry.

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
| `stopId` | `int64` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |
| `stoppedBy` | `string` |

### GET `/settlement/payout-stop/merchants`

`GET /settlement/payout-stop/merchants` lists the stops of one merchant in force, newest first, a page at a time. The rows are the open blocks of one merchant that money-service answers, with `blockId`, `before` and `nextBefore` are a `blockId`, and 503 `PAYOUT_CONTROL_NOT_READ` answers when its control was not read. [`GET /settlement/payout-stop/merchants/export`](#get-settlementpayout-stopmerchantsexport) exports the same rows and answers the same 503. `merchantId` of a stop goes to money-service as the member number without leading zeros.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `stops[].cause` | `one of EVIDENCE_GAP, LEDGER_DOES_NOT_RECONCILE, STAFF, UNKNOWN` |
| `stops[].liftReason` | `string` |
| `stops[].liftReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `stops[].liftReference` | `string` |
| `stops[].liftedAt` | `instant` |
| `stops[].liftedBy` | `string` |
| `stops[].merchantId` | `string` |
| `stops[].reason` | `string` |
| `stops[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `stops[].reference` | `string` |
| `stops[].stopped` | `boolean` |
| `stops[].stoppedAt` | `instant` |
| `stops[].stoppedBy` | `string` |
| `nextBefore` | `int64` |

### GET `/settlement/payout-stop/merchants/export`

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`stopId`, `merchantId`, `stopped`, `cause`, `stoppedAt`, `stoppedBy`, `reasonCode`, `reason`, `reference`, `liftedAt`, `liftedBy`, `liftReasonCode`, `liftReason`, `liftReference`, `blockId`

### GET `/settlement/payouts`

`GET /settlement/payouts` lists the payouts of a status, the batches first, newest first, and then those of the old sender, newest first by `payoutId`, decision [0319](decisions/0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md). `size` is 1 to 200 and 50 when it is not sent. `before` is the `nextBefore` of the page before: the `payoutId`, a number as before, when the last row was a payout of the old sender, and the string `batch-` and the id of the batch when it was a batch. Anything else answers 400 `INVALID_PAGE`. Without a batch, which is the case until `PAYMENT_PREPARE_PAYOUTS` is on, the answer is as it was before with new fields only. A batch is one row for all its payments. `batchId`, `payoutDay` and `paymentCount` name it, `requestId` is `payout-batch-` and its id, and `payoutId`, `publicId`, `paymentId`, `attempt`, `paymentStatus`, `bankName` and `bankAccountNumber` are null. For a payout of the old sender `batchId` and `payoutDay` are null and `paymentCount` is 1. `requestedAt` is when the batch was made and `answeredAt` when payment-service kept its outcome. No action on a payout takes a batch. Each batch is listed under one status:

| Outcome of the batch | `payoutStatus` | Further fields | In the list of the merchant |
| --- | --- | --- | --- |
| None yet | `UNCONFIRMED` | none | yes |
| Moved | `PAID` | `transactionNumber` of the bank | yes |
| Moved and sent back by the bank | `PAID` | `transactionNumber` and `returnNumber` | yes, with `returned` true |
| Refused by the bank | `REFUSED` | `transactionNumber` when the bank named one | yes, `notPaidReason` `PAYOUT_REFUSED` |
| Not sent | `NOT_SENT` | none | no |
| Cancelled | `CLOSED_AS_NOT_PAID` | `outcome` `BANK_VOIDED` | no |

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64 or string` | no |
| `size` | `int32` | no |
| `status` | `string` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `int64 or string` |
| `payouts` | `list of object` |
| `payouts[].acknowledgedAt` | `instant` |
| `payouts[].amount` | `int64` |
| `payouts[].answeredAt` | `instant` |
| `payouts[].attempt` | `int32` |
| `payouts[].bankAccountNumber` | `string` |
| `payouts[].bankName` | `string` |
| `payouts[].batchId` | `string` |
| `payouts[].lastAttempt` | `boolean` |
| `payouts[].merchantId` | `string` |
| `payouts[].outcome` | `one of BANK_VOIDED, BANK_SAID_NOT_PAID, CLOSED_WITHOUT_THE_BANK` |
| `payouts[].paymentCount` | `int64` |
| `payouts[].paymentId` | `int64` |
| `payouts[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payouts[].payoutId` | `int64` |
| `payouts[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `payouts[].publicId` | `string` |
| `payouts[].refusalCode` | `string` |
| `payouts[].refusalMessage` | `string` |
| `payouts[].requestId` | `string` |
| `payouts[].requestedAt` | `instant` |
| `payouts[].returnNumber` | `int64` |
| `payouts[].transactionNumber` | `int64` |
| `payouts[].waitingSeconds` | `int64` |

### GET `/settlement/payouts/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` | yes |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`payoutId`, `requestId`, `paymentId`, `attempt`, `merchantId`, `amount`, `bankName`, `bankAccountLast4`, `payoutStatus`, `refusalCode`, `refusalMessage`, `paymentStatus`, `lastAttempt`, `requestedAt`, `answeredAt`, `acknowledgedAt`, `outcome`, `waitingSeconds`, `publicId`, `batchId`, `payoutDay`, `paymentCount`, `transactionNumber`, `returnNumber`

The file holds the batches of the status first and then the payouts of the old sender, as the list does, one line for each payout.

### GET `/settlement/refunds`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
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
| `refunds[].ledgerDefectAt` | `instant` |
| `refunds[].feeBack` | `int64` |
| `refunds[].ledgerEntryKey` | `string` |
| `refunds[].memo` | `string` |
| `refunds[].merchantId` | `string` |
| `refunds[].merchantShare` | `int64` |
| `refunds[].orderId` | `string` |
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].paymentPublicId` | `string` |
| `refunds[].publicId` | `string` |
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

`refundId`, `paymentId`, `merchantId`, `payerId`, `amount`, `feeBack`, `merchantShare`, `reason`, `memo`, `requesterKind`, `requester`, `reference`, `refundStatus`, `refusalReason`, `approvalReason`, `afterPayout`, `ledgerEntryKey`, `requestedAt`, `concludedAt`, `ledgerDefectAt`, `publicId`, `paymentPublicId`

### GET `/settlement/unpaid-payments`

`GET /settlement/unpaid-payments` lists the paid payments that no settlement run paid out, each with the reason it waits, and pages as every queue of work does, by `requestedAt` and then `paymentId`, the oldest first: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before. `reason` keeps the payments of one reason, and a reason it does not know answers 400 `UNPAID_REASON_UNKNOWN`. It answers `nextAfter`, null on the last page, `total`, the payments of the reason asked, or of every reason, and `byReason`, the payments of each reason that has any, whatever `reason` asked. The reason of a payment comes from the rules of payment-service, not from a column, so each page reads every unpaid payment and sends only the page. `payoutPrepared` is true while the payment is in a batch without an outcome, or in one that moved and whose payments are not settled yet: banking-service sends the batch once the ledger lets it go, and the answer does not say what holds it back. The reason of such a payment is `PAYOUT_UNCONFIRMED`, also when the last attempt of the old sender, which `payoutId` and `payoutStatus` still name, was refused or not sent, decision [0319](decisions/0319-a-batch-is-one-payout-in-the-lists-the-report-and-the-alert.md). `MERCHANT_SWITCHED_OFF` is the reason of a merchant that is switched off and of a member that was not [admitted](#put-merchantsmerchantidadmission), because only a merchant that was admitted and is switched on is paid, decision [0283](decisions/0283-only-a-merchant-that-was-admitted-and-is-switched-on-is-paid-out.md). Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `reason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, ENTRY_NOT_POSTABLE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_CLOSED_WITHOUT_THE_BANK, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `byReason` | `list of object` |
| `byReason[].payments` | `int64` |
| `byReason[].reason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, ENTRY_NOT_POSTABLE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_CLOSED_WITHOUT_THE_BANK, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` |
| `nextAfter` | `string` |
| `payments` | `list of object` |
| `payments[].amount` | `int64` |
| `payments[].franchiseId` | `string` |
| `payments[].paidAt` | `instant` |
| `payments[].paymentId` | `int64` |
| `payments[].payoutId` | `int64` |
| `payments[].payoutPrepared` | `boolean` |
| `payments[].payoutStatus` | `one of UNCONFIRMED, PROCESSING, PAID, NOT_SENT, REFUSED, PAID_DESPITE_REFUSAL, NEEDS_REVIEW, CLOSED_AS_PAID, CLOSED_AS_NOT_PAID, CLOSED_BUT_PAID` |
| `payments[].publicId` | `string` |
| `payments[].reason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_PAYOUTS_STOPPED, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, ENTRY_NOT_POSTABLE, PAYOUT_UNCONFIRMED, PAYOUT_PROCESSING, PAYOUT_NEEDS_REVIEW, PAYOUT_NOT_SENT, PAYOUT_CLOSED_WITHOUT_THE_BANK, PAYOUT_REFUSED, PAYOUT_CLOSED_BUT_PAID, PAYOUT_NOT_SETTLED, NOT_TRIED` |
| `payments[].requestId` | `string` |
| `payments[].waitingSeconds` | `int64` |
| `total` | `int64` |

### GET `/settlement/unpaid-payments/export`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `reason` | `one of the reasons of `GET /settlement/unpaid-payments`` | no |

Request body: none

Response body: `text/csv`, UTF-8 with a byte order mark, one header line and one line for each row, with the columns

`paymentId`, `requestId`, `franchiseId`, `amount`, `reason`, `paidAt`, `waitingSeconds`, `payoutId`, `payoutStatus`, `publicId`, `payoutPrepared`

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

`POST /checkout/sessions` opens a checkout session for an order of the merchant the key belongs to.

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
| `paymentPublicId` | `string` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### POST `/merchants/{merchantId}/api-keys`

`POST /merchants/{merchantId}/api-keys` creates an API key of a merchant and shows it once.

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

`POST /payment/checkout/{sessionId}/approve` pays a session from the wallet of the member who approves it.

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
| `paymentPublicId` | `string` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### POST `/payment/finish-settlement`

`POST /payment/finish-settlement` marks one paid payment as settled whose last payout moved money at the bank, and refuses any other with 409 `PAYOUT_NOT_PAID`. Nothing in this release calls it.

`POST /payment/finish-settlement` takes `{"paymentId":"<id>"}`. It settles a `PAID` payment only when the last payout attempt of the payment moved money at the bank, `PAID`, `PAID_DESPITE_REFUSAL`, `CLOSED_AS_PAID` or `CLOSED_BUT_PAID`, the condition under which the settlement run settles one, which also recorded the payout in the ledger before it sent it. It then confirms the payout with `POST /ledger/payouts/confirm` on money-service and runs one `UPDATE ... SET payment_status = 'SETTLED' WHERE payment_id = $1 AND payment_status = 'PAID'` that also requires a payout attempt of the payment in one of those four states, so no caller of the store marks a payment settled that no payout paid. When the call changes the row it publishes `MERCHANT_PAID_OUT` and `PAYMENT_SETTLED`, as a settlement run does. A `PAID` payment without such an attempt answers 409 with `{"error":"PAYOUT_NOT_PAID"}`, or with `{"error":"REFUND_IN_PROGRESS"}` when its payout has not started and a refund of it is open or it is refunded in full, and nothing changes: no call to money-service, no row and no payout. When money-service does not confirm the payout, the call answers 503 with `{"error":"PAYOUT_NOT_RECORDED"}` and the payment stays `PAID` until the next run or call confirms it. The call that changes the row answers `{"paymentId":<id>,"paymentStatus":"SETTLED","alreadySettled":false}`. A payment that is already settled answers the same with `"alreadySettled":true` and changes nothing. A `REQUESTED` or `FAILED` payment answers 409 with `{"error":"PAYMENT_NOT_PAID"}`, and an unknown id answers 404 with `{"error":"PAYMENT_NOT_FOUND"}`. So it only finishes a settlement whose money already moved, which the next run would finish too, and it sends nothing to the bank. It stays for a settlement-service of 0.7.0 that runs during a rollout or a rollback. No gateway routes it, the admin console has no button for it, and auth-service refuses it to every staff role.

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

### POST `/payment/jobs/{name}/pause`

`POST /payment/jobs/{name}/pause` keeps the job from starting a run until `until`, and only an admin may send it through the gateway. `until` is an instant after the clock of the database and at most seven days later: without one that can be read it answers 400 `INVALID_PAUSE_UNTIL`, and outside that range 400 `PAUSE_TOO_LONG`. A pause is over at `until` without a resume. It withdraws a run that was asked for and has not begun, which `change.withdrewChange` names, and asks the open run to stop: that run asks the ledger at most once more and ends `INCOMPLETE`, as `stopped` in [`GET /payment/ledger-passes`](#get-paymentledger-passes). A pause of a paused job is kept as a new pause with its own end. It moves no money and clears no finding. `until` belongs to the request, so the same key with another `until` is refused.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /payment/jobs/{name}`](#get-paymentjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |
| `until` | `instant` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/payment/jobs/{name}/resume`

`POST /payment/jobs/{name}/resume` ends the pause of the job before its time. It answers 409 `JOB_NOT_PAUSED` when no pause is in force, also when the end of one has passed. It starts nothing: the next look starts a run in a period in which none started. A run that a pause asked to stop is not taken up again, however soon the resume comes, and [`POST /payment/jobs/{name}/run-now`](#post-paymentjobsnamerun-now) asks for the run of that period.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /payment/jobs/{name}`](#get-paymentjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/payment/jobs/{name}/run-now`

`POST /payment/jobs/{name}/run-now` asks for one run of the job outside its schedule, which the next look of an instance starts, a minute later at most. It answers 409 `JOB_PAUSED` while a pause is in force and 409 `JOB_RUNNING` while a run is open, also one that was asked to stop and has not ended. When another request waits, it answers the change of that one and keeps nothing under its own key. The run it starts has `startedBy` `STAFF` and `askedByChange`, reads what the run of the timer reads, and moves no money.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /payment/jobs/{name}`](#get-paymentjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/payment/ledger-findings/{findingId}/accept`

The Payment ledger check page of the admin console sends it. `POST /payment/ledger-findings/{findingId}/accept` records that a person looked at the difference a finding shows and leaves it as it is, with `reasonCode`, `reason` and `reference`, where the evidence is kept, and answers the finding. Without `reference` it answers 400 `EVIDENCE_REQUIRED`. It moves no money, gives none back, and changes no payment, no entry, no payout, no finding and no pass. `paymentService` and `ledger` are the values of the finding as `GET /payment/ledger-findings` showed them. When the finding shows something else by now, it answers 409 `FINDING_CHANGED` and keeps nothing. The finding counts again for its alert as soon as a pass sees it with another value.

It answers 404 `FINDING_NOT_FOUND` for an id no finding has, 409 `FINDING_CLEARED` for a cleared finding, 409 `FINDING_NOT_ACCEPTABLE` for a payment that was not compared or has not ended, 409 `FINDING_EVIDENCE_CUT` when `ledger` reached 4,000 characters, and 409 `FINDING_ALREADY_ACCEPTED` when the finding is accepted as it is, also for a repeat of a request whose answer was lost.

Request body: `object`

| Field | Type |
| --- | --- |
| `ledger` | `string` |
| `paymentService` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `entryKey` | `string` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of PAYMENT_WITHOUT_A_DEBIT, DEBIT_OF_A_FAILED_PAYMENT, DEBIT_DIFFERS, DEBIT_WITHOUT_A_PAYMENT, LEDGER_EVIDENCE_BROKEN, REFUND_WITHOUT_AN_ENTRY, ENTRY_OF_A_REFUND_NOT_MADE, REFUND_DIFFERS, REFUND_ENTRY_WITHOUT_A_REFUND, REFUNDS_OVER_THE_PAYMENT, REFUND_EVIDENCE_BROKEN, PAYOUT_WITHOUT_AN_ENTRY, ENTRY_OF_A_PAYOUT_NOT_MADE, PAYOUT_DIFFERS, STILL_OPEN, NOT_COMPARED, REFUND_STILL_OPEN, REFUND_NOT_COMPARED` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.paymentService` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.staff` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `passesSeen` | `int64` |
| `paymentId` | `int64` |
| `paymentService` | `string` |
| `postingXid` | `string` |
| `refundId` | `int64` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, STILL_OPEN, CLEARED` |

### POST `/payment/ledger-findings/{findingId}/withdraw`

`POST /payment/ledger-findings/{findingId}/withdraw` takes the acceptance of a finding back with `reasonCode` and `reason`, so that the finding counts again, and answers the finding. The acceptance stays in the list of the actions. It answers 409 `FINDING_NOT_ACCEPTED` when the last action on the finding is not an acceptance, and 404 `FINDING_NOT_FOUND` and 409 `FINDING_CLEARED` as [`accept`](#post-paymentledger-findingsfindingidaccept) does.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `entryKey` | `string` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of PAYMENT_WITHOUT_A_DEBIT, DEBIT_OF_A_FAILED_PAYMENT, DEBIT_DIFFERS, DEBIT_WITHOUT_A_PAYMENT, LEDGER_EVIDENCE_BROKEN, REFUND_WITHOUT_AN_ENTRY, ENTRY_OF_A_REFUND_NOT_MADE, REFUND_DIFFERS, REFUND_ENTRY_WITHOUT_A_REFUND, REFUNDS_OVER_THE_PAYMENT, REFUND_EVIDENCE_BROKEN, PAYOUT_WITHOUT_AN_ENTRY, ENTRY_OF_A_PAYOUT_NOT_MADE, PAYOUT_DIFFERS, STILL_OPEN, NOT_COMPARED, REFUND_STILL_OPEN, REFUND_NOT_COMPARED` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.paymentService` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.staff` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `passesSeen` | `int64` |
| `paymentId` | `int64` |
| `paymentService` | `string` |
| `postingXid` | `string` |
| `refundId` | `int64` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, STILL_OPEN, CLEARED` |

### POST `/payment/old-payouts/closure`

`POST /payment/old-payouts/closure` closes the old way of paying a merchant for good: [the single grant](flow-states.md#the-closure-of-the-single-grant) at the ledger first, then [the old payout sender](flow-states.md#the-closure-of-the-old-payout-sender) at banking-service, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). It cannot be undone, and nothing reopens either side. Only a staff member with the role `settlement-admin`, or 403 `OLD_PAYOUT_CLOSURE_NEEDS_AN_ADMIN`. The admin console routes it for the role `admin` and passes the roles of the token, so the caller holds `admin` and `settlement-admin`. Decision [0315](decisions/0315-one-request-closes-the-old-payouts-at-the-ledger-first-and-only-under-the-stop.md) says why the order is this one.

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `irreversible` | `boolean` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- `runId`, `reasonCode`, `reason` and `reference` are as for [the handover](#post-paymentold-payoutspaymentidhandover), and both rows keep the staff member with them.
- `irreversible` has to be `true`, or 400 `OLD_PAYOUT_CLOSURE_NOT_CONFIRMED` and nothing changed. It keeps a body that was written for the handover from closing anything.
- 409 `OLD_PAYOUT_CLOSURE_OVER_A_BATCH`, and nothing changed, while the ledger is open and a merchant has more `PAID` payments than the 10,000 one batch carries. `merchantIds` names the first 20. After the closure such a merchant would get no batch at all, so its payments are paid the old way first. [The forecast](#get-paymentold-payoutsforecast) says the same for the days ahead, which this request does not judge.
- 409 `OLD_PAYOUT_CLOSURE_NEEDS_THE_STOP`, and nothing changed on either side, while the staff did not stop every payout. The ledger decides this under its own locks, see [its closure](#post-ledgerpayoutssingle-grant-closure), and banking-service is not asked.
- 503 when the payments that wait could not be counted. Nothing changed.

Otherwise the answer is 200 with `runId` and a `decision`.

| `decision` | With | Meaning |
| --- | --- | --- |
| `CLOSED` | `ledger`, `banking` | Both sides are closed. Each object is the row that side keeps: `closedAt`, `staff`, `reasonCode`, `reference` and `service`. They name the first request that closed that side, which can be another person than the caller |
| `ASKED` | `waitsFor`, and `ledger` once it is closed | Not finished. `LEDGER_NOT_ANSWERED`: the ledger did not answer, and banking-service was not asked. It may have closed or not, [the read](#get-paymentold-payoutsclosure) says which. `BANKING_NOT_ANSWERED`: the ledger is closed and banking-service did not answer. Send the same request again |

- The same request sent again ends what an earlier one left, whoever sends it and with whatever reason: a side that is closed keeps its first row and is not written again.
- Once the ledger is closed the request goes on to banking-service without the two checks above, also when the stop was lifted meanwhile. Between the two steps only the stop holds the old sender, which asks the ledger for no grant. When the stop was lifted, it pays the old way. The batches wait for banking-service, so nothing is paid twice.

Response body: `object`

| Field | Type |
| --- | --- |
| `banking` | `object` |
| `banking.closedAt` | `instant` |
| `banking.reasonCode` | `string` |
| `banking.reference` | `string or null` |
| `banking.service` | `string` |
| `banking.staff` | `string` |
| `decision` | `one of CLOSED, ASKED` |
| `ledger` | `object` |
| `ledger.closedAt` | `instant` |
| `ledger.reasonCode` | `string` |
| `ledger.reference` | `string or null` |
| `ledger.service` | `string` |
| `ledger.staff` | `string` |
| `runId` | `string` |
| `waitsFor` | `string` |

### POST `/payment/old-payouts/{paymentId}/handover`

`POST /payment/old-payouts/{paymentId}/handover` hands the payout of one payment over from the old sender, the one that sends one transfer for each payment, to the batches, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). Only a staff member with the role `settlement-admin`, or 403 `OLD_PAYOUT_HANDOVER_NEEDS_AN_ADMIN`. The admin console routes it for the role `admin` and passes the roles of the token, so the caller holds `admin` and `settlement-admin`. The [states](flow-states.md#the-mark-of-a-handover-at-the-payment) say what each step keeps.

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- `runId` is the UUID of the run of the cutover, and not the one of zeros only. `reasonCode` and `reason` are required as for every command of the staff, `reference` is optional. Anything else is 400 `INVALID_REQUEST`.
- 404 `PAYMENT_NOT_FOUND` when no payment has the id.
- 409 `OLD_PAYOUT_NOT_TO_HAND_OVER`, and nothing changed, when the attempts of the payment are judged neither `TO_HAND_OVER` nor `TO_ASK_THE_LEDGER`. `verdict` is the [verdict](flow-states.md#the-verdict-on-a-payout-of-the-old-sender), or `NOT_A_PAYOUT_OF_THE_OLD_SENDER` for a payment that is not `PAID`, has no amount of a payout, has attempts and nothing to send, or already belongs to the batches, or `TOO_MANY_ATTEMPTS` above 100 attempts.
- A payment without an attempt, the verdict `TO_ASK_THE_LEDGER`, goes one of three ways. Without `payout_posted_at` it is raised, whether it sends money or an offset takes all of it. With `payout_posted_at` and money to send it is handed over like a payment with attempts, with `settlement-<paymentId>`, the request id its first attempt would have had, as its one attempt. With `payout_posted_at` and nothing to send it is settled.
- 409 `OLD_PAYOUT_HANDOVER_OF_ANOTHER_RUN`, and nothing changed, when another run asked first. `runId` names it.
- 503 when the database could not be read or written, or when a payment was settled and its flow could not be told. The same request can be sent again.

Otherwise the answer is 200 with `paymentId`, `runId` and a `decision`. The same request sent again finishes what an earlier one left and answers the same once the handover ended.

| `decision` | With | Meaning |
| --- | --- | --- |
| `HANDED_OVER` | `handedOverAt` | The ledger took the payout. The payment leaves in a batch |
| `SETTLED` | `settledAt` | The payment had no attempt, `payout_posted_at` and nothing to send, and [the ledger holds something for it](#get-ledgerpayout-batchesrecordedpaymentid). It is `SETTLED`, no request went to the bank or was written at the ledger, and the settlement flow got `SETTLEMENT_STARTED`, `MERCHANT_PAID_OUT` and `PAYMENT_SETTLED`, which the same request sends again. The stop of the payouts and the closures are not asked for, because nothing can leave |
| `RAISED` | `raisedAt` | The payment had no attempt, no `payout_posted_at`, the bank holds no transfer with `settlement-<paymentId>` and [the ledger holds nothing for it](#get-ledgerpayout-batchesrecordedpaymentid). It is put up for the batches, which record its payout once the stop is lifted. Nothing was written at the ledger |
| `REFUSED` | `reason` | Final. `OLD_TRANSFER_MOVED` when the bank says a transfer moved money, or the reason of the ledger about the payout, see [the handover at the ledger](#post-ledgerpayout-batcheshandovers), or `LEDGER_HOLDS_THE_PAYOUT` when the ledger holds something for a payment that was to be raised, or `LEDGER_HOLDS_NOTHING_OF_THE_PAYOUT` when the ledger holds nothing for a payment that was to be settled. The payment waits for a person |
| `ASKED` | `waitsFor` | Not finished, and no new attempt is written for the payment meanwhile. `OLD_SENDER_NOT_CLOSED`, `TRANSFER_NOT_PROVED`, `BANKING_NOT_ANSWERED`, `LEDGER_NOT_ANSWERED`, or a reason of the ledger that is not about the payout, such as `PAYOUTS_NOT_STOPPED` or `SINGLE_GRANTS_NOT_CLOSED`. Send the same request again once the cause is gone |

Response body: `object`

| Field | Type |
| --- | --- |
| `decision` | `string` |
| `handedOverAt` | `string` |
| `paymentId` | `string` |
| `raisedAt` | `string` |
| `reason` | `string` |
| `runId` | `string` |
| `settledAt` | `string` |
| `waitsFor` | `string` |

### POST `/payment/payout-accounts/seed`

`POST /payment/payout-accounts/seed` fixes, for one page of the merchants that were admitted before `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` was on, the funding account each is paid to now as its first payout account, for the cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073). It writes rows of `first_payout_account` with the source `SEED` and asks banking-service to designate nothing: the job [`designate-first-payout-accounts`](flow-states.md#the-first-payout-account-of-a-merchant) hands each row over. Only a staff member with the role `settlement-admin`, or 403 `PAYOUT_ACCOUNT_SEED_NEEDS_AN_ADMIN`. The admin console routes it for the role `admin` and passes the roles of the token, so the caller holds `admin` and `settlement-admin`. Decision [0312](decisions/0312-a-seed-fixes-the-first-payout-account-and-a-refused-merchant-names-its-own.md).

Query parameters:

| Parameter | Type |
| --- | --- |
| `after` | `string` |
| `size` | `int32` |

Request body: `object`

| Field | Type |
| --- | --- |
| `runId` | `string` |
| `reasonCode` | `string` |
| `reason` | `string` |
| `reference` | `string` |

- `runId`, `reasonCode`, `reason` and `reference` are as for [the handover](#post-paymentold-payoutspaymentidhandover), and each row keeps them with the staff member. `size` is 1 to 200, 50 when it is not sent, and `after` the `nextAfter` of the page before, or 400 `INVALID_QUEUE_PAGE`.
- 409 `PAYOUT_ACCOUNT_SEED_SWITCHED_OFF`, and nothing was read or written, on an instance whose `PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS` is off, because an admission on that instance would still store no row.
- The page is the admitted merchants by their number. A member that was not admitted is not in it. A merchant that has a row, of an admission, of a seed or one its merchant finished, is counted in `notedBefore` and is not written again, so the same request sent again changes nothing, and another run does not replace the run of a row.
- For a merchant without a row, banking-service is asked for [its current account](#get-bankingaccountmembershipid), outside any transaction. A valid account with its registration is stored as the row and counted in `fixed`. The row is written only if no other row came first, so two instances, or an admission at the same time, leave one row with one source.
- A merchant without a valid funding account gets a row that is `REFUSED` with `NO_FUNDING_ACCOUNT` and without a registration, and is counted in `refused` under that reason. Nothing replaces its account: the merchant names it itself.
- A merchant banking-service did not answer about, or answered about without the id of the registration, is counted in `skipped` and gets no row. An answer that could not be read is never taken as a missing account. Send the page again.
- 503 when the database could not be read or written. The rows written before it stay, and the same request is sent again.

Send the next page with `nextAfter` until it is null.

Response body: `object`

| Field | Type |
| --- | --- |
| `fixed` | `int64` |
| `nextAfter` | `string` |
| `notedBefore` | `int64` |
| `refused` | `object` |
| `runId` | `string` |
| `skipped` | `int64` |

### POST `/payment/request`

`POST /payment/request` takes a payment from the paying member's wallet. It reads a JSON body and answers 415 to a form.

`POST /payment/request` takes a JSON body with `requestId`, `requestMembershipId`, `franchiseId` and `requestPrice`.

`requestPrice` is a whole number of won from 1 to 10000000, the same limit as money-service. Any other price answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.

A member is valid once it has registered a bank account, see [Sign-up of a member](flow-states.md#sign-up-of-a-member). The paying member must be a valid member, or the request answers 400 with `{"error":"INVALID_PAYER"}`. The merchant, `franchiseId`, must be a valid corporate member that was [admitted as a merchant](#put-merchantsmerchantidadmission), or the request answers 400 with `{"error":"INVALID_MERCHANT"}` and stores nothing, and must not be switched off, or the request answers 400 with `{"error":"MERCHANT_SUSPENDED"}`. payment-service checks all three only on the first request with an id, the way remittance-service checks the sender and the receiver.

The server sets the fee from the merchant's record in the `merchant` table, which holds the merchant's member id, its fee rate in basis points and its status, `ACTIVE` or `SUSPENDED`. The admission stores the record at 300 basis points, 3%, and `ACTIVE`, and writes both terms to `merchant_term_change` with the reason code `ENROLLED` and no staff member. A payment stores no record of a merchant and asks banking-service nothing. The rate of the merchant is stored on the payment, so a later change of the rate leaves the payments taken before it as they are. A fee rate in the body is ignored. Decision [0051](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0051-merchant-model-in-payment-service.md).

The fee is `floor(requestPrice * basis points / 10000)` won, so any fraction of a won goes to the merchant. The payout is `requestPrice - fee`. Both are stored on the payment when it is taken, and a check constraint keeps `fee + payout = request_price`. The unit tests of `src/domain.rs` pin the rounding at the edges: 33 won at 3% has the fee 0, 34 won has the fee 1, and 10000000 won has the fee 300000.

`requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id stores a `payment` row with the status `REQUESTED` through `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and commits it before anything else. Then payment-service calls `POST /money/decrease` with the request id `payment-<paymentId>-decrease`, so money-service takes the price once however often the call is repeated.

A debit that succeeds moves the payment to `PAID`, and a balance lower than the price moves it to `FAILED`. Both answer 200 with the payment. Each move is one `UPDATE ... WHERE payment_status = 'REQUESTED'`.

A repeated request with the same id and the same payer, merchant and price answers with the stored payment. A payment that is still `REQUESTED` calls money-service again with the same debit id, even when the payer or the merchant changed since the first request, so a payment whose debit landed ends `PAID` and one whose debit was refused ends `FAILED`. A request that reuses an id for another payment answers 409 with `{"error":"REQUEST_ID_REUSED"}`. When the last action of a staff member on a `REQUESTED` payment in review is a close, which did not finish, the repeated request does not call money-service and answers 409 with `{"error":"PAYMENT_BEING_CLOSED"}`, so a repeated request does not pay a payment once a staff member has started to close it. A request that read the payment before the close started still sends its debit. When that debit is applied and the close did not finish, payment-service logs an error with the payment id, see [limitations](limitations.md). A second close finishes it, and a retry by a staff member after it lets the request call money-service again ([#656](https://github.com/chrysaor/jaypay-rs/issues/656)).

When money-service gives no answer, the request answers 503 with `{"error":"PAYMENT_NOT_CONFIRMED"}` and the payment stays `REQUESTED` until the same request is sent again or the sweep finishes it.

When PostgreSQL does not answer, the request answers 500 with the default error body, and `/health` and `/health/ready` on the management port answer 503 `DOWN` until it answers again, so Kubernetes takes the pod out of its Service. `/health/live` stays `UP`.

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
| `confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `publicId` | `string` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |
| `sweepAttempts` | `int32` |

### POST `/payment/reviews/{paymentId}/close`

`POST /payment/reviews/{paymentId}/close` closes a payment of that list by the answer of money-service, decision [0091](decisions/archive/0.15.0/0091-a-payment-in-review-is-closed-by-voiding-its-debit-first.md). It reads the same body as `retry`, writes a `CLOSE` row to `review_action` with the outcome `STARTED`, and asks money-service to void `payment-<paymentId>-decrease`. `VOIDED` and `FAILED` end the payment `FAILED`, and `APPLIED` finishes it `PAID`. It answers the payment with `debit`, what money-service answered, and writes a second `CLOSE` row with the outcome `DEBIT_VOIDED`, `DEBIT_FAILED` or `DEBIT_APPLIED` in the transaction that changes the payment, with the voided request id in `voided_request_id`. When money-service does not answer, or answers `NOT_SETTLED`, it writes the outcome `VOID_NOT_CONFIRMED`, answers 503 with `VOID_NOT_CONFIRMED` and the payment stays in review. A debit that answers with the status `4` of a voided id ends the payment `FAILED`.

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
| `confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `debit` | `one of VOIDED, FAILED, APPLIED` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `publicId` | `string` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |
| `sweepAttempts` | `int32` |

### POST `/payment/reviews/{paymentId}/retry`

`POST /payment/reviews/{paymentId}/retry` sends the debit `payment-<paymentId>-decrease` once more, which debits once, and answers the payment as it is afterwards, `PAID`, `FAILED` or still `REQUESTED`. It reads `reasonCode`, `reason` and an optional `reference` and refuses as the review actions of remittance-service do, and writes a row to `review_action` before it sends the debit, so a retry that cannot be recorded sends nothing. A trigger refuses every update and delete of that table. No action closes such a payment without the answer of money-service, because nobody knows whether the payer was debited.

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
| `confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `publicId` | `string` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |
| `sweepAttempts` | `int32` |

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
| `ledgerDefectAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `paymentPublicId` | `string` |
| `publicId` | `string` |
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

`POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` reconciles the merchants once more with a reason.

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

### POST `/settlement/payout-authority/adoption`

`POST /settlement/payout-authority/adoption` adopts a new incarnation of the payout control of money-service in place of the one this service keeps, after the database of money-service was restored and its incarnation replaced, see [a payout control after a recovery](runbooks/payout-control-incarnation.md). The gateway routes it on the settlement site as [`GET /settlement/payout-authority`](#get-settlementpayout-authority), to the role `settlement-admin` alone, with the same 403 `VIEW_NOT_OPEN` and 403 `HANDOVER_NEEDS_AN_ADMIN`. No page of the settlement site sends it. `from` is the incarnation in `activation.incarnation` of this service and `to` the one money-service has now, both UUIDs, and `reasonCode` and `reason` are required as for every action of staff. A body without `from` or `to`, or with one that is no UUID, answers 400 `INVALID_REQUEST`. It takes no `commandKey`: `from` and `to` name one adoption.

It adopts only when all of this holds, and a refusal changed nothing:

- This service adopted a control before. Otherwise 409 `NOTHING_ADOPTED_YET`: nothing adopts a control into a database that never had one.
- It keeps `from`. Otherwise 409 `NOT_THE_INCARNATION_KEPT` with the one it keeps in `incarnation`.
- money-service answers [`GET /ledger/payout-control`](#get-ledgerpayout-control). Otherwise 503 `PAYOUT_CONTROL_NOT_READ`, after which the same request is sent again.
- That control is of the incarnation `to`. Otherwise 409 `NOT_THE_INCARNATION_OF_THE_CONTROL` with the one it answered in `incarnation`.
- The control is enforced. Otherwise 409 `PAYOUT_CONTROL_NOT_ENFORCED`.
- A reconciliation of that incarnation completed, so that `evidenceReadAt` is set. Otherwise 409 `NO_RECONCILIATION_OF_THE_INCARNATION`. The age of that read is not looked at: an old one keeps the payouts waiting after the adoption as it does at any other time.
- A block of every payout with the cause `STAFF` is open. Otherwise 409 `PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION`. A block of the ledger or of an evidence gap does not count. So the adoption itself starts no payout: they start when a staff member lifts that stop with [`POST /settlement/payout-stop/lift`](#post-settlementpayout-stoplift).
- Each merchant whose block this service kept at its last read of the control before, in `payout_block_read`, has an open block in the control now. Otherwise 409 `STOPS_NOT_PUT_BACK` with those merchants in `merchantIds`. Merchants are compared by their number, whatever the `blockId` and the cause of the block.

The last check, the change of `activation.incarnation` and the record are one transaction that holds the row of `payout_authority`, and the control is read before it, so no lock is held while money-service is asked. The other fields of `activation` stay as they are. The record is one row of `payout_authority_change` with the change `INCARNATION_ADOPTED`, the staff member, and in `detail` `from`, `to`, `reasonCode`, `reason`, `reference`, `revision` and `evidenceReadAt` of the control, its open `blocks`, and in `blocksReadBefore` the rows of `payout_block_read` as they were, which the next read of the control replaces.

`outcome` is `ADOPTED` with `from`, `to`, the `revision` and `evidenceReadAt` of the control and its open `blocks`. When this service keeps `to` already, by the same request sent before or at the same moment on another instance, `outcome` is `ADOPTED_BEFORE` and nothing is written: `from`, `adoptedBy` and `adoptedAt` are those of the record of that adoption, left out when this service keeps `to` without one, as is `from` for the first control, which this service adopted by itself in place of none. money-service is not asked then.

Request body: `object`

| Field | Type |
| --- | --- |
| `from` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `to` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `adoptedAt` | `instant` |
| `adoptedBy` | `string` |
| `blocks[].blockId` | `int64` |
| `blocks[].cause` | `one of STAFF, LEDGER, EVIDENCE_GAP` |
| `blocks[].merchantId` | `string` |
| `blocks[].openedAt` | `instant` |
| `blocks[].reason` | `string` |
| `blocks[].reasonCode` | `string` |
| `blocks[].reference` | `string` |
| `blocks[].scope` | `one of GLOBAL, MERCHANT` |
| `blocks[].staff` | `string` |
| `evidenceReadAt` | `instant` |
| `from` | `string` |
| `outcome` | `one of ADOPTED, ADOPTED_BEFORE` |
| `revision` | `int64` |
| `to` | `string` |

### POST `/settlement/payout-stop`

`POST /settlement/payout-stop` stops every payout or those of one merchant with a reason code and a reason. The stop is a block of money-service. While this service adopted no control it answers 503 `PAYOUT_CONTROL_NOT_READ` and nothing is written, see [the states](flow-states.md#settlement-and-payout). `commandKey` is required, one for each stop a staff member means, and a body without it answers 400 `PAYOUT_COMMAND_NOT_NAMED`. payment-service sends it to [`POST /ledger/payout-blocks`](#post-ledgerpayout-blocks) and answers the receipt: `outcome` `OPENED` with `blockId`, `scope`, `cause`, `incarnation` and `revision`, and the same key answers the same receipt again. A stop under another key while a block of staff of the same scope is open answers 409 `PAYOUTS_ALREADY_STOPPED`, another refusal of money-service answers 409 `PAYOUT_CONTROL_REFUSED` with `answeredStatus`, `answeredError` and `answeredMessage`, and no answer of money-service, a 429 or a 5xx is 503 `PAYOUT_CONTROL_NOT_READ`, after which the same request is sent again.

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
| `stopId` | `int64` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |
| `stoppedBy` | `string` |

### POST `/settlement/payout-stop/lift`

`POST /settlement/payout-stop/lift` lifts a payout stop in force with a reason code, a reason and a reference. It lifts one block of money-service, and answers 503 `PAYOUT_CONTROL_NOT_READ` while this service adopted no control. `commandKey` and `blockId` are required, and for a block of staff `revision` and `incarnation` too, as [`GET /settlement/payout-stop`](#get-settlementpayout-stop) answered them in `control` when the staff member read the block, so 400 `PAYOUT_COMMAND_NOT_NAMED` answers a body without them. A block of staff goes to [`POST /ledger/payout-blocks/{blockId}/lift`](#post-ledgerpayout-blocksblockidlift), and a block that staff did not open goes to [`POST /ledger/payout-blocks/{blockId}/lift-by-reconciliation`](#post-ledgerpayout-blocksblockidlift-by-reconciliation), which lifts a block of the ledger after a reconciliation that is young enough. The answer is the receipt with `outcome` `LIFTED`, and the same key answers the same receipt again after the block is lifted. A block that is not open under another key, or one of another merchant than `merchantId` names, answers 409 `PAYOUTS_NOT_STOPPED`, and every other refusal answers 409 `PAYOUT_CONTROL_REFUSED` with `answeredError`, such as `STALE_EVIDENCE` when the control changed since it was read or `LEDGER_MISMATCH_FOUND` when the ledger still differs. A row of `payout_stop` is history: it stops nothing and is not lifted.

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
| `stopId` | `int64` |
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
| `publicId` | `string` |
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
| `publicId` | `string` |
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
| `publicId` | `string` |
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
| `publicId` | `string` |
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
| `publicId` | `string` |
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
| `publicId` | `string` |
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
| `confirmation` | `one of CONFIRMING, RETRYING, IN_REVIEW` |
| `fee` | `int64` |
| `feeRateBasisPoints` | `int32` |
| `franchiseId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payout` | `int64` |
| `publicId` | `string` |
| `requestId` | `string` |
| `requestMembershipId` | `string` |
| `requestPrice` | `int64` |
| `requestedAt` | `instant` |
| `sweepAttempts` | `int32` |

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
| `ledgerDefectAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `paymentPublicId` | `string` |
| `publicId` | `string` |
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
| `ledgerDefectAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `paymentPublicId` | `string` |
| `publicId` | `string` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, MEMBER, STAFF` |

### POST `/settlement/refunds/{refundId}/close`

`POST /settlement/refunds/{refundId}/close` ends a `NO_WALLET_TO_RECEIVE` refund as `REFUSED` with `CLOSED_BY_STAFF`. It first keeps the reason and the reference in `review_action` as `REFUND_CLOSE_STARTED`. Then it asks the ledger to make the refund void with [`POST /ledger/refunds/void`](#post-ledgerrefundsvoid). A refund the ledger recorded is not closed and answers 409 `REFUND_IN_THE_LEDGER`: ask again finishes it as `SUCCEEDED`, except one sent before the ledger decided refunds. When the ledger does not say that the refund is void, the close answers 503 `REFUND_NOT_VOIDED` and the refund stays as it is. The same request can be sent again.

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
| `ledgerDefectAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `paymentPublicId` | `string` |
| `publicId` | `string` |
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
| `ledgerDefectAt` | `instant` |
| `feeBack` | `int64` |
| `ledgerEntryKey` | `string` |
| `memo` | `string` |
| `merchantId` | `string` |
| `merchantShare` | `int64` |
| `orderId` | `string` |
| `payerId` | `string` |
| `paymentId` | `int64` |
| `paymentPublicId` | `string` |
| `publicId` | `string` |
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

`PUT /merchants/{merchantId}` changes the fee rate and the status of a merchant with a reason.

`PUT /merchants/{merchantId}` takes `{"feeRateBasisPoints":<0 to 1000>,"merchantStatus":"ACTIVE"|"SUSPENDED","reasonCode":...,"reason":...,"reference":...}`, a fee rate of at most 10%, stores both terms and answers with the record. Another fee rate answers 400 `INVALID_FEE_RATE`, another status 400 `INVALID_MERCHANT_STATUS`, both checked first, then the reason, the reason code and the staff member as the review actions do: 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` and 403 `STAFF_NOT_NAMED` without `X-JayPay-Staff`. In the transaction of the change it writes one row to `merchant_term_change` for each term whose value changed, with the value before and after, the staff member, the reason code, the reason, the reference and the time, and a change whose row cannot be written changes nothing and answers 500. A request that changes no value writes no row. A trigger refuses every update and delete of that table. The migration `0008` adds the table and writes the terms of every merchant that exists as its first rows, with the reason code `HISTORY_STARTED`. Decision [0066](decisions/archive/0.14.0/0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md). A member that was not [admitted](#put-merchantsmerchantidadmission) answers 404 `MERCHANT_NOT_FOUND` and gets no record. It asks no other service. The admin console calls it for an operator or an admin.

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
| `admittedAt` | `instant` |
| `businessNumber` | `string` |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |
| `payoutAccount` | `object` |
| `representativeName` | `string` |
| `suspendedAt` | `instant` |
| `suspensionReason` | `string` |
| `suspensionReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, HISTORY_STARTED` |

### PUT `/merchants/{merchantId}/admission`

`PUT /merchants/{merchantId}/admission` admits a corporate member with a checked bank account as a merchant.

`PUT /merchants/{merchantId}/admission` takes `{"businessNumber":...,"representativeName":...,"termsAccepted":true}` and answers the record of the merchant, as `GET /merchants/{merchantId}` does. It is the only request that makes a merchant: a payment, a checkout session, an API key and a change of the terms take only a member that was admitted. The server decides at once, and a refusal stores nothing. Decision [0282](decisions/0282-a-merchant-is-a-member-that-was-admitted-with-a-checked-account.md).

- The member itself sends it through the customer site, and the admission records `MEMBER`. A staff member sends it with `X-JayPay-Staff`, and the admission records that name. Without either, 403 `STAFF_NOT_NAMED`. Another member answers 403 `NOT_YOUR_MEMBERSHIP`.
- `businessNumber` is the business registration number, ten digits or the same as `NNN-NN-NNNNN`, whose last digit is its check digit, or 400 `INVALID_BUSINESS_NUMBER`. `representativeName` is 1 to 100 characters without control characters, or 400 `INVALID_REPRESENTATIVE_NAME`. `termsAccepted` must be `true`, or 400 `TERMS_NOT_ACCEPTED`. The three are checked in this order, before any other service is asked.
- The member must be a valid corporate member at membership-service, or 400 `INVALID_MERCHANT`.
- The member must have a [current account](#get-bankingaccountmembershipid) at banking-service, or 400 `NO_BANK_ACCOUNT`. payment-service asks the bank about that account, and whether the business of `businessNumber` holds it, through [`POST /banking/info`](#post-bankinginfo). An account the bank refuses answers what its registration would: 400 `BANK_ACCOUNT_UNKNOWN_TO_THE_BANK`, 400 `BANK_ACCOUNT_SUSPENDED`, 400 `BANK_ACCOUNT_HOLDER_MISMATCH`, or 400 `INVALID_BANK_ACCOUNT` for the company account of JayPay.
- 503 `MEMBERSHIP_NOT_CONFIRMED` when membership-service gets no answer, and 503 `BANK_ACCOUNT_NOT_CONFIRMED` when banking-service gets none, answers without the id of the registration, calls the account valid without saying that the holder is confirmed, or refuses the account without a code this version knows. Nothing is stored, and the same request is sent again.
- One transaction writes the record of the merchant with its two `ENROLLED` rows of `merchant_term_change`, when the member has none, and the row of `merchant_admission`: the business number, the representative, the id of the registration that was checked, the time the terms were accepted, who sent it and when. A merchant of an earlier release keeps its record, its fee rate and its history.
- The same request again answers 200 with what is stored and writes nothing, also from two instances at once. Another business number or representative for a member that was admitted answers 409 `MERCHANT_ALREADY_ADMITTED`. A business number of another merchant answers 409 `BUSINESS_NUMBER_TAKEN`, and of two members that send one number together one is admitted.
- An admission is not changed and not withdrawn. The account is checked once: a merchant may register another account, and banking-service chooses the account of each payout.
- `representativeName` is in no log line and no event.

Request body: `object`

| Field | Type |
| --- | --- |
| `businessNumber` | `string` |
| `representativeName` | `string` |
| `termsAccepted` | `boolean` |

Response body: `object`

| Field | Type |
| --- | --- |
| `admittedAt` | `instant` |
| `businessNumber` | `string` |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |
| `payoutAccount` | `object` |
| `representativeName` | `string` |
| `suspendedAt` | `instant` |
| `suspensionReason` | `string` |
| `suspensionReasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER, HISTORY_STARTED` |

### PUT `/merchants/{merchantId}/payout-account`

`PUT /merchants/{merchantId}/payout-account` takes the first payout account from a merchant whose registered account could not be designated.

`PUT /merchants/{merchantId}/payout-account` takes `{"bankCode":...,"bankAccountNumber":...}`, asks banking-service for [the first designation](#post-bankingpayout-accountsmerchantiddesignation) with the source `MERCHANT` and the business number of the admission as the holder, and answers the payout account as banking-service does. It is only for a merchant whose row of [`first_payout_account`](flow-states.md#the-first-payout-account-of-a-merchant) is `REFUSED`. A change of an account that exists is [another request](#put-bankingpayout-accountsmerchantid). The gateway opens it to the customer site only. Decision [0312](decisions/0312-a-seed-fixes-the-first-payout-account-and-a-refused-merchant-names-its-own.md).

- Only the merchant itself, signed in on the customer site and brought by a service that proved itself, or 403 `PAYOUT_ACCOUNT_ONLY_BY_ITS_MERCHANT`: a staff member, a service and a request with a staff header beside the member are refused. Another member, no member and two member headers answer 403 `NOT_YOUR_MEMBERSHIP`.
- `bankCode` is three digits and `bankAccountNumber` 1 to 64 characters with a digit, or 400 `INVALID_PAYOUT_ACCOUNT`, before banking-service is asked.
- 404 `MERCHANT_NOT_FOUND` for a member that was not admitted.
- 409 `PAYOUT_ACCOUNT_BEING_DESIGNATED`, and banking-service is not asked, while the merchant has no row or its row is not decided. The account it registered is still being handed over, or the seed has not reached it.
- 409 `PAYOUT_ACCOUNT_ALREADY_DESIGNATED`, and banking-service is not asked, when the row was designated from the registered account.
- Otherwise the row first keeps that the merchant asked, `merchant_asks_open` one higher and `merchant_asked_at`, in a statement of its own, and then banking-service is asked, with no transaction open. When it keeps the account, the row becomes `DESIGNATED` with `merchant_named_at`, `last_answer` keeps why the registered account was refused, and the answer is 200 with the account, its number masked.
- When banking-service says that the merchant already has another payout account, the row becomes `DESIGNATED` as well and the answer is 409 `PAYOUT_ACCOUNT_ALREADY_DESIGNATED` with `payoutAccount`, the account that is kept, its number masked.
- 409 `PAYOUT_ACCOUNTS_NOT_OPEN` while banking-service takes no payout account yet, which is until [the old payout sender is closed](flow-states.md#the-closure-of-the-old-payout-sender). The row stays `REFUSED`, and the request takes its one of `merchant_asks_open` away, because nothing was kept.
- What the bank says about the account is answered with the code of banking-service and a sentence for the merchant: 400 `BANK_ACCOUNT_HOLDER_MISMATCH`, 400 `BANK_ACCOUNT_UNKNOWN_TO_THE_BANK`, 400 `BANK_ACCOUNT_SUSPENDED`, 400 `INVALID_BANK_ACCOUNT`, 400 `INVALID_PAYOUT_ACCOUNT` for a bank code that is not listed, and 503 `BANK_ACCOUNT_NOT_CONFIRMED`. The row stays `REFUSED`, and the request takes its one of `merchant_asks_open` away.
- 503 `PAYOUT_ACCOUNT_NOT_ANSWERED` when banking-service gave no answer, an answer that cannot be read, an answer for another merchant or any other refusal. The row stays `REFUSED`, and it is not known whether the account was kept, so `merchant_asks_open` stays above 0 and the next run of `designate-first-payout-accounts` [reads at banking-service](flow-states.md#the-first-payout-account-of-a-merchant) whether the merchant has a payout account, and ends the row when it has.
- The same request sent again ends the same way, also after an answer that was lost and after payment-service stopped between the answer of banking-service and its own row: banking-service answers 200 for the account it kept, and the row is finished then. A merchant that does not send it again is finished by the job, which only reads. Another account sent after it answers 409 `PAYOUT_ACCOUNT_ALREADY_DESIGNATED` with the account that is kept. Of two accounts sent at once one is kept and the other is told so.
- The account number is in no log line.

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `accountId` | `string` |
| `bankAccountNumber` | `string` |
| `bankCode` | `string` |
| `bankName` | `string` |
| `designatedAt` | `instant` |
| `eligibleAt` | `instant` |
| `merchantId` | `string` |
| `revision` | `int64` |
| `source` | `string` |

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

**Every answer with a remittance**

Every answer with a remittance carries `remittanceId`, `requestId`, `fromMembershipId`, `remittanceType`, `toMembershipId`, `toBankName`, `toBankAccountNumber`, `amount`, `remittanceStatus` and `requestedAt`, in that order. `make smoke` sends money between two members, repeats the remittance, reuses its id for another amount, sends more than the balance, a bad amount and a remittance to the sender, sends money to a bank account and repeats it, and checks that the two wallets always hold the same total.

### GET `/remittance/approvals`

`GET /remittance/approvals` and `POST /remittance/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` list and decide the requests of remittance-service, see [Approval of an action on money](services.md#approval-of-an-action-on-money).

It pages newest first: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, the `approvalId` of the last row. It answers `approvals` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `approvals` | `list of object` |
| `approvals[].action` | `string` |
| `approvals[].amount` | `int64` |
| `approvals[].approvalId` | `int64` |
| `approvals[].decisions` | `list of object` |
| `approvals[].decisions[].decidedAt` | `instant` |
| `approvals[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `approvals[].decisions[].reason` | `string` |
| `approvals[].decisions[].reasonCode` | `string` |
| `approvals[].decisions[].reference` | `string` |
| `approvals[].decisions[].staff` | `string` |
| `approvals[].detail` | `object` |
| `approvals[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `approvals[].outcome` | `string` |
| `approvals[].reason` | `string` |
| `approvals[].reasonCode` | `string` |
| `approvals[].reference` | `string` |
| `approvals[].requestedAt` | `instant` |
| `approvals[].requestedBy` | `string` |
| `approvals[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `approvals[].subject` | `string` |
| `approvals[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |
| `nextBefore` | `int64` |

### GET `/remittance/jobs`

`GET /remittance/jobs` lists the scheduled jobs of remittance-service, which is one: `check-remittances-against-the-ledger`, the [check against the ledger](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger), decision [0260](decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). Each job is answered as by [`GET /remittance/jobs/{name}`](#get-remittancejobsname). The Scheduled jobs page of the admin console reads it every 15 seconds, and shows the jobs of the services that answered when another did not.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `jobs` | `list of object` |
| `jobs[].lastRun` | `object, null` |
| `jobs[].lastRun.endedAt` | `instant` |
| `jobs[].lastRun.failure` | `string` |
| `jobs[].lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `jobs[].lastRun.runId` | `int64` |
| `jobs[].lastRun.startedAt` | `instant` |
| `jobs[].lastRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].lastRun.stopped` | `boolean` |
| `jobs[].name` | `string` |
| `jobs[].nextSlotAt` | `instant` |
| `jobs[].offsetSeconds` | `int64` |
| `jobs[].openRun` | `object, null` |
| `jobs[].openRun.leasedBy` | `string` |
| `jobs[].openRun.leasedUntil` | `instant` |
| `jobs[].openRun.movedAt` | `instant` |
| `jobs[].openRun.runId` | `int64` |
| `jobs[].openRun.startedAt` | `instant` |
| `jobs[].openRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].openRun.stopAskedByChange` | `int64` |
| `jobs[].overdueSlotAt` | `instant, null` |
| `jobs[].paused` | `object, null` |
| `jobs[].paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].paused.changeId` | `int64` |
| `jobs[].paused.changedAt` | `instant` |
| `jobs[].paused.pausedUntil` | `instant` |
| `jobs[].paused.reason` | `string` |
| `jobs[].paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].paused.reference` | `string` |
| `jobs[].paused.requestKey` | `string` |
| `jobs[].paused.staff` | `string` |
| `jobs[].paused.withdrewChange` | `int64` |
| `jobs[].periodSeconds` | `int64` |
| `jobs[].readAt` | `instant` |
| `jobs[].runAsked` | `object, null` |
| `jobs[].runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].runAsked.changeId` | `int64` |
| `jobs[].runAsked.changedAt` | `instant` |
| `jobs[].runAsked.pausedUntil` | `instant` |
| `jobs[].runAsked.reason` | `string` |
| `jobs[].runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].runAsked.reference` | `string` |
| `jobs[].runAsked.requestKey` | `string` |
| `jobs[].runAsked.staff` | `string` |
| `jobs[].runAsked.withdrewChange` | `int64` |
| `jobs[].states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### GET `/remittance/jobs/{name}`

`GET /remittance/jobs/{name}` answers one scheduled job with what it does at `readAt`, the clock of the database, read in one snapshot. Nothing of it is stored as a state. `periodSeconds` and `offsetSeconds` are its schedule: one run starts in each period of the clock, at the first look after the offset, and `nextSlotAt` is when the next period begins.

`states` holds `PAUSED` while a pause is in force, with the change in `paused`, and beside it at most one of the others. With an open run, `openRun`: `STOPPING` when a pause asked it to stop, `stopAskedByChange`, else `RUNNING` while an instance holds its lease, else `STALLED` when it did not move for 600 seconds, else `WAITING`. Without one: `RUN_ASKED` when a staff member asked for a run that has not begun, with the change in `runAsked`, else `IDLE` when the job is not paused and not overdue. `OVERDUE` stands, also beside `RUN_ASKED`, when the job is not paused, the run before started before the slot of now, and that slot began 600 seconds ago or longer, or half of `periodSeconds` ago when that is less. `overdueSlotAt` is when that slot began, and null otherwise. A job that never ran is not overdue, and neither is a slot in which a pause or a run ended, because a start in that slot may have been turned away. `lastRun` is the run that ended last, also while another is open, and null before the first: `result` is `PASS`, `MISMATCH` or `INCOMPLETE` for a check against the ledger and `DONE`, `STOPPED` or `FAILED` for the deletion of money-query-service, `stopped` says that a pause or the end of its process cut the run, and `failure` holds what failed and is null unless `result` is `FAILED`. `STALLED` and `OVERDUE` are words for a reader and nothing acts on them. `STOPPING` stays until the run ended, also after a resume. `staff` of a change is null for a caller that is not the admin console.

It answers 404 `JOB_NOT_FOUND` for a name remittance-service runs no job under.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `lastRun` | `object, null` |
| `lastRun.endedAt` | `instant` |
| `lastRun.failure` | `string` |
| `lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `lastRun.runId` | `int64` |
| `lastRun.startedAt` | `instant` |
| `lastRun.startedBy` | `one of TIMER, STAFF` |
| `lastRun.stopped` | `boolean` |
| `name` | `string` |
| `nextSlotAt` | `instant` |
| `offsetSeconds` | `int64` |
| `openRun` | `object, null` |
| `openRun.leasedBy` | `string` |
| `openRun.leasedUntil` | `instant` |
| `openRun.movedAt` | `instant` |
| `openRun.runId` | `int64` |
| `openRun.startedAt` | `instant` |
| `openRun.startedBy` | `one of TIMER, STAFF` |
| `openRun.stopAskedByChange` | `int64` |
| `overdueSlotAt` | `instant, null` |
| `paused` | `object, null` |
| `paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `paused.changeId` | `int64` |
| `paused.changedAt` | `instant` |
| `paused.pausedUntil` | `instant` |
| `paused.reason` | `string` |
| `paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `paused.reference` | `string` |
| `paused.requestKey` | `string` |
| `paused.staff` | `string` |
| `paused.withdrewChange` | `int64` |
| `periodSeconds` | `int64` |
| `readAt` | `instant` |
| `runAsked` | `object, null` |
| `runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `runAsked.changeId` | `int64` |
| `runAsked.changedAt` | `instant` |
| `runAsked.pausedUntil` | `instant` |
| `runAsked.reason` | `string` |
| `runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `runAsked.reference` | `string` |
| `runAsked.requestKey` | `string` |
| `runAsked.staff` | `string` |
| `runAsked.withdrewChange` | `int64` |
| `states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### GET `/remittance/jobs/{name}/changes`

`GET /remittance/jobs/{name}/changes` lists what staff did to the job, newest first: every `PAUSE`, `RESUME` and `RUN_NOW` with the reason, the reference, the key of the request and the time. `pausedUntil` is set on a `PAUSE`, and `withdrewChange` on a `PAUSE` that withdrew a run that was asked for. `staff` is null for a caller that is not the admin console. A request that was refused keeps no change. It answers 404 `JOB_NOT_FOUND` and 400 `INVALID_PAGE`.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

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
| `changes[].action` | `one of PAUSE, RESUME, RUN_NOW` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].pausedUntil` | `instant` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].requestKey` | `string` |
| `changes[].staff` | `string` |
| `changes[].withdrewChange` | `int64` |
| `nextBefore` | `int64` |

### GET `/remittance/ledger-findings`

`GET /remittance/ledger-findings` lists what the [check of the remittances against the ledger](flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger) found, newest first, a page at a time. `state=open`, the default, lists what `RemittancesDifferFromTheLedger` counts, `accepted` what a person accepted and that still shows the same, `not-compared` the remittances a pass could not compare and `all` every finding, the cleared ones too. Another `state` answers 400 `INVALID_STATE`, and a `size` or a `before` that is no page 400 `INVALID_PAGE`. `remittanceService` and `ledger` are what each side showed when a pass last saw the finding. `namedId` is the id of the remittance, and for an `ENTRY_WITHOUT_A_REMITTANCE` what the key of the entry names, which need not be the id of a remittance. For that kind `ledger` is what the ledger kept under the id when a step last asked about it, and it starts with `entries walked` while it holds only the keys a page of the walk read. `lastAction` is the newest action on the finding and null when there is none, and names `staff` only to the admin console. A finding whose `state` is `OPEN` although its `lastAction` is an `ACCEPT` shows something else than what was accepted, which `lastAction` holds.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `state` | `one of open, accepted, not-compared, all` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `findings` | `list of object` |
| `findings[].clearedAt` | `instant` |
| `findings[].clearedPassId` | `int64` |
| `findings[].findingId` | `int64` |
| `findings[].firstPassId` | `int64` |
| `findings[].firstSeenAt` | `instant` |
| `findings[].kind` | `one of MISSING, UNEXPECTED, MISMATCH, ENTRY_WITHOUT_A_REMITTANCE, NOT_COMPARED` |
| `findings[].lastAction` | `object, null` |
| `findings[].lastAction.actedAt` | `instant` |
| `findings[].lastAction.actionId` | `int64` |
| `findings[].lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `findings[].lastAction.ledger` | `string` |
| `findings[].lastAction.reason` | `string` |
| `findings[].lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `findings[].lastAction.reference` | `string` |
| `findings[].lastAction.remittanceService` | `string` |
| `findings[].lastAction.staff` | `string` |
| `findings[].lastPassId` | `int64` |
| `findings[].lastSeenAt` | `instant` |
| `findings[].ledger` | `string` |
| `findings[].namedId` | `string` |
| `findings[].passesSeen` | `int64` |
| `findings[].remittanceService` | `string` |
| `findings[].state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |
| `nextBefore` | `int64` |

### GET `/remittance/ledger-findings/{findingId}/actions`

`GET /remittance/ledger-findings/{findingId}/actions` lists every action on a finding, newest first, and names the staff member only to the admin console. An `ACCEPT` holds the `remittanceService` and the `ledger` it accepted, a `WITHDRAW` neither. An id no finding has answers 404 `FINDING_NOT_FOUND`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `actions` | `list of object` |
| `actions[].actedAt` | `instant` |
| `actions[].actionId` | `int64` |
| `actions[].action` | `one of ACCEPT, WITHDRAW` |
| `actions[].ledger` | `string` |
| `actions[].reason` | `string` |
| `actions[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `actions[].reference` | `string` |
| `actions[].remittanceService` | `string` |
| `actions[].staff` | `string` |
| `nextBefore` | `int64` |

### GET `/remittance/ledger-passes`

`GET /remittance/ledger-passes` lists the passes of that check, newest first, with what each counted. An empty list of findings says nothing about the ledger unless a pass ended as `PASS` here, and the Remittance ledger check page of the admin console says which of the two it is. `result`, `findings` and `endedAt` are null while a pass runs. `findings` and `result` count an accepted finding like any other.

`startedBy` says whether the timer or a staff member started the pass, `TIMER` or `STAFF`, and `askedByChange` names the request to run, a change of [`GET /remittance/jobs/{name}/changes`](#get-remittancejobsnamechanges). `entriesFrom` is the place the walk started from and `entriesUntil` the bound the ledger told, both transaction ids as text and null until the walk has them. `walked` says that the walk reached that bound and moved the place. `entriesNotAsked` is how many open `ENTRY_WITHOUT_A_REMITTANCE` the pass did not ask the ledger about. `stopAskedByChange` names the pause that asked the pass to stop, also while it still runs, and `stopped` is true once such a pass ended `INCOMPLETE`. `ledgerWentBack` says that the ledger answered from an earlier state than before. `asksFailed` counts the questions in a row the ledger did not answer, and `leasedBy` and `leasedUntil` name the instance that works on the pass now. `entriesWalked` counts the entries the walk read, `entriesOfRemittances` those that name a remittance, and `remittancesRead` the listed remittances the pass compared, which is `matched`, `inProgress`, `differing` and `notCompared` together. A pass that read the lap counts the old remittances and the old entries of the lap in them too.

`lap` is the lap over the old remittances and the old entries the pass read from at its end, as the lap is now and not as that pass left it, and null on a pass that read none. `lapReadSince` is when the pass began to read it. `lap.reads` is `REMITTANCES` while the lap reads the remittances and `ENTRIES` once it reads the journal. `lap.remittancesRead` and `lap.entriesRead` count what every pass read of it. `lap.endedAt` without `lap.givenUpBy` says that the lap read every remittance there was when it began and every entry the journal had when it came to it. `lap.givenUpBy` says why a lap ended before that, which is that the ledger went back. `lap.heldBy` is the answer of the ledger that kept the last step from moving the lap. `lap.afterTheLedgerWentBack` marks a lap that began when the pass gave its place up.

`listed` is the list of the remittances that wait to be compared as it is now, whatever page of the passes is asked for: `remittances` is how many rows `remittance_ledger_to_compare` holds and `oldestListedAt` when the oldest of them was listed, null for an empty list.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `listed` | `object` |
| `listed.oldestListedAt` | `instant` |
| `listed.remittances` | `int64` |
| `nextBefore` | `int64` |
| `passes` | `list of object` |
| `passes[].askedByChange` | `int64` |
| `passes[].asksFailed` | `int32` |
| `passes[].differing` | `int64` |
| `passes[].endedAt` | `instant` |
| `passes[].entriesFrom` | `string` |
| `passes[].entriesNotAsked` | `int64` |
| `passes[].entriesOfRemittances` | `int64` |
| `passes[].entriesUntil` | `string` |
| `passes[].entriesWalked` | `int64` |
| `passes[].findings` | `int64` |
| `passes[].inProgress` | `int64` |
| `passes[].lap` | `object` |
| `passes[].lap.afterTheLedgerWentBack` | `boolean` |
| `passes[].lap.endedAt` | `instant` |
| `passes[].lap.entriesRead` | `int64` |
| `passes[].lap.givenUpBy` | `string` |
| `passes[].lap.heldBy` | `string` |
| `passes[].lap.lapId` | `int64` |
| `passes[].lap.movedAt` | `instant` |
| `passes[].lap.reads` | `string` |
| `passes[].lap.remittancesRead` | `int64` |
| `passes[].lap.startedAt` | `instant` |
| `passes[].lapReadSince` | `instant` |
| `passes[].leasedBy` | `string` |
| `passes[].leasedUntil` | `instant` |
| `passes[].ledgerWentBack` | `boolean` |
| `passes[].matched` | `int64` |
| `passes[].movedAt` | `instant` |
| `passes[].notCompared` | `int64` |
| `passes[].passId` | `int64` |
| `passes[].phase` | `one of WALKING, COMPARING, LOOKING_AGAIN, ENDED` |
| `passes[].remittancesRead` | `int64` |
| `passes[].result` | `one of PASS, MISMATCH, INCOMPLETE` |
| `passes[].startedAt` | `instant` |
| `passes[].startedBy` | `one of TIMER, STAFF` |
| `passes[].stopAskedByChange` | `int64` |
| `passes[].stopped` | `boolean` |
| `passes[].walked` | `boolean` |

### GET `/remittance/reviews`

`GET /remittance/reviews` lists, oldest first, the remittances the sweep gave up on, the unfinished ones that used all their sweeps, with `reviewReason` `SWEEP_GAVE_UP`, the `TRANSFERRING` ones whose bank has said it still processes the transfer for longer than `REMITTANCE_BANK_PROCESSING_REVIEW_SECONDS`, `BANK_STILL_PROCESSING`, the `TRANSFERRING` ones whose inquiry has not reached the bank for longer than the same setting, `BANK_NOT_REACHED`, the `COMPLETED` ones the bank refused although their money moved and that nobody confirmed, `BANK_ANSWER_MISMATCH`, and the `REFUNDED` ones the bank paid after a person closed them as not paid without the bank and that nobody acknowledged, `REFUNDED_BUT_PAID`, listed first. Each has `remittanceId`, `requestId`, `fromMembershipId`, `amount`, `state`, `requestedAt`, `ageSeconds`, `attempts`, `lastError`, which says what it waits for and, when the last action was a refund that was refused, why, `reviewReason`, and the last answer of the bank: `bankAnswer`, `bankAnsweredAt`, `bankProcessingSince`, `bankUnreachedSince`, `refusalCode`, `refusalMessage` and `bankAnswerMismatch`, null where the bank gave none.

It pages as every queue of work does, by `requestedAt` and then `remittanceId`, the oldest first so the remittance that waited longest is on the first page: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last remittance. It answers `reviews`, `nextAfter`, null on the last page, and `total`, the remittances of the whole queue. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `reviews` | `list of object` |
| `reviews[].ageSeconds` | `int64` |
| `reviews[].amount` | `int64` |
| `reviews[].attempts` | `int32` |
| `reviews[].bankAnswer` | `one of APPLIED, REFUSED, REFUSED_BUT_MOVED, NEVER_RECEIVED, VOIDED, STILL_PROCESSING, BEING_SENT, BANK_DID_NOT_ANSWER, NO_TRANSFER, BANKING_DID_NOT_ANSWER` |
| `reviews[].bankAnswerMismatch` | `boolean` |
| `reviews[].bankAnsweredAt` | `instant` |
| `reviews[].bankProcessingSince` | `instant` |
| `reviews[].bankUnreachedSince` | `instant` |
| `reviews[].fromMembershipId` | `string` |
| `reviews[].lastError` | `string` |
| `reviews[].refundRefusal` | `one of NO_DECREASE, DECREASE_NOT_APPLIED, ALREADY_REFUNDED, REFUNDED_IN_PART, NOT_WAITING_FOR_THE_BANK, NOT_REFUNDABLE, ENTRY_NOT_POSTABLE` |
| `reviews[].refundRefusedAt` | `instant` |
| `reviews[].refusalCode` | `string` |
| `reviews[].refusalMessage` | `string` |
| `reviews[].remittanceId` | `string` |
| `reviews[].requestId` | `string` |
| `reviews[].requestedAt` | `instant` |
| `reviews[].reviewReason` | `one of REFUNDED_BUT_PAID, REFUND_REFUSED, SWEEP_GAVE_UP, BANK_STILL_PROCESSING, BANK_NOT_REACHED, BANK_ANSWER_MISMATCH` |
| `reviews[].state` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `total` | `int64` |

### GET `/remittance/{membershipId}`

`GET /remittance/{membershipId}` returns the remittances a member sent or received, a page at a time.

`GET /remittance/{membershipId}` returns the remittances of the member, newest first by the time of the request and then by `remittanceId`: every one the member sent, and the ones the member received that are `COMPLETED`, because the others never reached the receiver's wallet. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.

It pages newest first: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before, an opaque mark of the time and the `remittanceId` of the last row, so remittances of the same time page without a gap. It answers `remittances` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `string` |
| `remittances` | `list of object` |
| `remittances[].amount` | `int64` |
| `remittances[].fromMembershipId` | `string` |
| `remittances[].remittanceId` | `string` |
| `remittances[].remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED, REFUND_CLOSED` |
| `remittances[].remittanceType` | `int32` |
| `remittances[].requestId` | `string` |
| `remittances[].requestedAt` | `instant` |
| `remittances[].toBankAccountNumber` | `string` |
| `remittances[].toBankName` | `string` |
| `remittances[].toMembershipId` | `string` |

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

### POST `/remittance/jobs/{name}/pause`

`POST /remittance/jobs/{name}/pause` keeps the job from starting a run until `until`, and only an admin may send it through the gateway. `until` is an instant after the clock of the database and at most seven days later: without one that can be read it answers 400 `INVALID_PAUSE_UNTIL`, and outside that range 400 `PAUSE_TOO_LONG`. A pause is over at `until` without a resume. It withdraws a run that was asked for and has not begun, which `change.withdrewChange` names, and asks the open run to stop: that run asks the ledger at most once more and ends `INCOMPLETE`, as `stopped` in [`GET /remittance/ledger-passes`](#get-remittanceledger-passes). A pause of a paused job is kept as a new pause with its own end. It moves no money and clears no finding. `until` belongs to the request, so the same key with another `until` is refused.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /remittance/jobs/{name}`](#get-remittancejobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |
| `until` | `instant` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/remittance/jobs/{name}/resume`

`POST /remittance/jobs/{name}/resume` ends the pause of the job before its time. It answers 409 `JOB_NOT_PAUSED` when no pause is in force, also when the end of one has passed. It starts nothing: the next look starts a run in a period in which none started. A run that a pause asked to stop is not taken up again, however soon the resume comes, and [`POST /remittance/jobs/{name}/run-now`](#post-remittancejobsnamerun-now) asks for the run of that period.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /remittance/jobs/{name}`](#get-remittancejobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/remittance/jobs/{name}/run-now`

`POST /remittance/jobs/{name}/run-now` asks for one run of the job outside its schedule, which the next look of an instance starts, a minute later at most. It answers 409 `JOB_PAUSED` while a pause is in force and 409 `JOB_RUNNING` while a run is open, also one that was asked to stop and has not ended. When another request waits, it answers the change of that one and keeps nothing under its own key. The run it starts has `startedBy` `STAFF` and `askedByChange`, reads what the run of the timer reads, and moves no money.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /remittance/jobs/{name}`](#get-remittancejobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/remittance/ledger-findings/{findingId}/accept`

The Remittance ledger check page of the admin console sends it. `POST /remittance/ledger-findings/{findingId}/accept` records that a person looked at the difference a finding shows and leaves it as it is, with `reasonCode`, `reason` and `reference`, where the evidence is kept, and answers the finding. Without `reference` it answers 400 `EVIDENCE_REQUIRED`, without a reason 400 `REVIEW_REASON_REQUIRED`, with an unknown `reasonCode` 400 `REVIEW_REASON_CODE_UNKNOWN`, and without the name of a staff member 403 `STAFF_NOT_NAMED`. It moves no money and changes no remittance, no entry of the ledger, no finding and no pass. `remittanceService` and `ledger` are the values of the finding as `GET /remittance/ledger-findings` showed them. When the finding shows something else by now, it answers 409 `FINDING_CHANGED` and keeps nothing. The finding counts again for `RemittancesDifferFromTheLedger` as soon as a step of a pass writes another value to it.

It answers 404 `FINDING_NOT_FOUND` for an id no finding has, 409 `FINDING_CLEARED` for a cleared finding, 409 `FINDING_NOT_ACCEPTABLE` for a remittance that was not compared and for an `ENTRY_WITHOUT_A_REMITTANCE` whose `ledger` holds only what a page of the walk read, 409 `FINDING_EVIDENCE_CUT` when `remittanceService` reached 2,000 characters or `ledger` 4,000, and 409 `FINDING_ALREADY_ACCEPTED` when the finding is accepted as it is, also for a repeat of a request whose answer was lost. Two staff members who accept the same finding at once keep one acceptance, and the other gets that answer.

Request body: `object`

| Field | Type |
| --- | --- |
| `ledger` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `remittanceService` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of MISSING, UNEXPECTED, MISMATCH, ENTRY_WITHOUT_A_REMITTANCE, NOT_COMPARED` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.remittanceService` | `string` |
| `lastAction.staff` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `namedId` | `string` |
| `passesSeen` | `int64` |
| `remittanceService` | `string` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |

### POST `/remittance/ledger-findings/{findingId}/withdraw`

`POST /remittance/ledger-findings/{findingId}/withdraw` takes the acceptance of a finding back with `reasonCode` and `reason`, so that the finding counts again, and answers the finding. The acceptance stays in the list of the actions. It answers 409 `FINDING_NOT_ACCEPTED` when the last action on the finding is not an acceptance, and 404 `FINDING_NOT_FOUND`, 409 `FINDING_CLEARED` and 403 `STAFF_NOT_NAMED` as [`accept`](#post-remittanceledger-findingsfindingidaccept) does.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of MISSING, UNEXPECTED, MISMATCH, ENTRY_WITHOUT_A_REMITTANCE, NOT_COMPARED` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.remittanceService` | `string` |
| `lastAction.staff` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `namedId` | `string` |
| `passesSeen` | `int64` |
| `remittanceService` | `string` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |

### POST `/remittance/transfer-proof`

Only banking-service with a verified direct identity can read this route. The gateway does not expose it. Send a JSON object with `remittanceId`, a canonical UUID. The request carries no account details.

With `REMITTANCE_TRANSFER_PROOFS=true`, a bank remittance in `TRANSFERRING` after a confirmed debit answers 200 with `remittanceId`, `requestId` (the transfer key), `destinationBank`, `destinationAccount` and `amount` in whole won. Keep the response out of logs. The read changes no state and grants no permission to send.

A malformed identifier gives 400. The identity check rejects an absent or invalid credential or a different caller. A disabled route, unknown remittance or ineligible state gives 404. A storage failure gives 503.

### POST `/remittance/request`

`POST /remittance/request` sends money to a member or to a bank account. It reads a JSON body and answers 415 to a form.

`POST /remittance/request` takes a JSON body with `requestId`, `fromMembershipId`, `remittanceType` and `amount`. `remittanceType` `0` sends to the member `toMembershipId`, and `1` sends to the bank account `toBankName` and `toBankAccountNumber`.

`amount` is a whole number of won from 1 to 10000000, the same limit as money-service. Any other amount answers 400 with `{"error":"INVALID_AMOUNT"}` and writes nothing.

A member is valid once it has registered a bank account, see [Sign-up of a member](flow-states.md#sign-up-of-a-member). The sender must be a valid member, or the request answers 400 with `{"error":"INVALID_SENDER"}`. A receiving member must be a valid member other than the sender, or the request answers 400 with `{"error":"INVALID_RECEIVER"}`. A bank account needs a name and a number of 1 to 64 characters that banking-service accepts, or the request answers 400 with `{"error":"INVALID_BANK_ACCOUNT"}`. Another `remittanceType` answers 400 with `{"error":"INVALID_REMITTANCE_TYPE"}`.

`requestId` is 1 to 64 letters, digits, `-` or `_`, chosen by the caller. The first request with an id checks the sender and the receiver, then stores a `remittance` row with a new UUID as `remittanceId` and the status `REQUESTED` through `INSERT ... ON CONFLICT (request_id) DO NOTHING`, and commits it before any money moves.

A repeated request with the same id and the same sender, receiver and amount answers with the stored remittance, or carries an unfinished one on from where it stopped. A request that reuses an id for another remittance answers 409 with `{"error":"REQUEST_ID_REUSED"}`.

When PostgreSQL does not answer, the request answers 500 with the default error body, and `/health` and `/health/ready` on the management port answer 503 `DOWN` until it answers again, so Kubernetes takes the pod out of its Service. `/health/live` stays `UP`.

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

`POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` records that a person claimed back the money of a remittance listed as `REFUNDED_BUT_PAID`, with the evidence in `reference`, which it requires. It first asks money-service to mark the claim of the transfer `RECOVERED` through `POST /ledger/bank-claims/recover`, and answers 503 `BANK_CLAIM_NOT_RECOVERED` and records nothing while money-service has not. The status of the remittance stays, and it leaves the list. Every other action answers 409 `ACTION_DOES_NOT_FIT` for such a remittance, and this action does for every other one.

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

`POST /remittance/reviews/{remittanceId}/close-as-paid` and `POST /remittance/reviews/{remittanceId}/close-as-not-paid` close a remittance listed as `BANK_STILL_PROCESSING` or `BANK_NOT_REACHED` with the evidence from the bank in `reference`, which they require, decision [0071](decisions/archive/0.14.0/0071-a-person-closes-a-remittance-the-bank-does-not-settle-with-evidence.md). Every other remittance answers 409 `ACTION_DOES_NOT_FIT`. Both write a row with the outcome `STARTED`, then ask the bank once more and store the answer. When the bank settled the transfer its answer decides instead of the person: `APPLIED` and `REFUSED_BUT_MOVED` confirm the transfer in the ledger and complete the remittance, `REFUSED`, `NEVER_RECEIVED` and `VOIDED` refund the sender, the outcome is `BANK_SAID_PAID` or `BANK_SAID_NOT_PAID`, and the answer carries `decidedBy` `BANK` and the stored `bankAnswer`. Otherwise the answer carries `decidedBy` `STAFF`. Closing as paid confirms the transfer in the ledger and completes the remittance. It answers 409 `TRANSFER_NEVER_SENT` when banking-service has no transfer, `NO_TRANSFER`, which the sweep then sends under the same request id, and 503 `LEDGER_NOT_CONFIRMED` when money-service does not confirm it. Closing as not paid voids `remittance-<remittanceId>-transfer` at banking-service, decision [0055](decisions/archive/0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md), which asks the bank to cancel a transfer it sent. When the void answers that the transfer is void, the outcome is `BANK_VOIDED`, and when it answers applied, the remittance completes with the outcome `BANK_SAID_PAID`. When the bank does not answer the cancel, it calls `POST /banking/firmbanking/close-as-not-paid`, and the outcome is `CLOSED_WITHOUT_THE_BANK`. Both of the first and the last turn the remittance to `REFUNDING` and refund the sender, and the answer carries the outcome in `outcome`. It answers 503 `VOID_NOT_CONFIRMED` and refunds nothing when banking-service does not answer. The sweep keeps asking the bank about a remittance closed without the bank, and an `APPLIED` answer marks it `paid_after_refund`, migration `0007`, which lists it with the reason `REFUNDED_BUT_PAID`.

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

`POST /remittance/reviews/{remittanceId}/close-refused-refund` closes a remittance listed as `REFUND_REFUSED`, with the evidence of what was done for the sender in `reference`, which it requires. It asks money-service for the refund once more first. When the ledger takes it, the remittance is `REFUNDED` with the outcome `LEDGER_REFUNDED`, when it answers `ALREADY_REFUNDED` the same with that outcome, and both answer `decidedBy` `LEDGER`. When it still refuses, the remittance ends as `REFUND_CLOSED` with `decidedBy` `STAFF`. When it does not answer, the action answers 503 `REFUND_NOT_CONFIRMED` and changes nothing. It moves no money and waits for no approval. `retry` on such a remittance asks the ledger once more, and every other action answers 409 `ACTION_DOES_NOT_FIT`.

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
| `refundRefusal` | `one of NO_DECREASE, DECREASE_NOT_APPLIED, ALREADY_REFUNDED, REFUNDED_IN_PART, NOT_WAITING_FOR_THE_BANK, NOT_REFUNDABLE, ENTRY_NOT_POSTABLE` |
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

`POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch` records that a person checked a remittance the bank refused although its money moved, with the evidence from the bank in `reference`, which it requires and answers 400 `REVIEW_REFERENCE_REQUIRED` without. It changes no money and no status, and the remittance leaves the list. Retry and refund answer 409 `ACTION_DOES_NOT_FIT` for such a remittance, and this action does for every other one.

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

`POST /remittance/reviews/{remittanceId}/refund` first voids what could still arrive, decision [0055](decisions/archive/0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md): `remittance-<remittanceId>-increase` at money-service for a `DEBITED` remittance to a member, `remittance-<remittanceId>-transfer` at banking-service for a `TRANSFERRING` one. A `DEBITED` remittance to a bank account has sent no transfer and a `REFUNDING` one has nothing left to arrive, so neither voids. Once the id is void it turns the remittance to `REFUNDING` and refunds the sender through money-service with the request id `remittance-<remittanceId>-refund`, so a repeat refunds once. A remittance that is still `REQUESTED` answers 409 with `{"error":"DEBIT_NOT_CONFIRMED"}`, because nobody knows whether the sender was debited. When the credit or the transfer was applied it answers 409 with `{"error":"REMITTANCE_ARRIVED"}`, refunds nothing and carries the remittance on, which completes it when the call answers. For a `TRANSFERRING` remittance it asks the bank first and stores the answer. After `APPLIED` or `REFUSED_BUT_MOVED` it answers 409 `REMITTANCE_ARRIVED` and completes the remittance. After `REFUSED`, `NEVER_RECEIVED` or `NO_TRANSFER` it voids and refunds. It answers 409 with `{"error":"BANK_ANSWER_UNKNOWN"}` only while the bank says it still processes the transfer, the transfer is being sent, or the bank or banking-service cannot be reached, and the sweep asks again. When the void gets no answer it answers 503 with `{"error":"VOID_NOT_CONFIRMED"}`, changes nothing, and the refund can be sent again. A late credit or transfer after the void normally answers as refused. If banking requires approval and the void preceded admission, the late transfer answers 500. Use [inquiry](#post-bankingfirmbankinginquire) to resolve the outcome and keep the same refund id.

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

`POST /remittance/reviews/{remittanceId}/retry` carries the remittance on once more through the code of the sweep and answers the remittance as it is afterwards. It changes no direction: a remittance that still gets no answer stays in the list.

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

## wallet-service

### GET `/money/top-ups/{membershipId}`

`GET /money/top-ups/{membershipId}` returns the top-ups of a member, a page at a time.

The gateway sends `GET /api/money/money/top-ups/{membershipId}` of the customer site and of the admin console here since the handover, see decision [0168](decisions/archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md). The answer has the shape money-service gave it: the top-ups of the member, newest first and then by `requestId`, each with `requestId`, `amount`, `status` (`PENDING`, `SUCCEEDED`, `FAILED`, `ROLLBACK_UNCONFIRMED` or `CHARGE_REFUSED_BUT_MOVED`) and `requestedAt`. It lists the top-ups wallet-service started and the ones money-service started, which wallet-service copied until 0.21.0, in one list. The status of a top-up of wallet-service follows its saga: `SUCCEEDED` once the wallet is credited, `FAILED` once it ended without money moved, the charge was refunded or a refund is on its way, `ROLLBACK_UNCONFIRMED` while the bank has not confirmed a refund or once that waits for a person, `CHARGE_REFUSED_BUT_MOVED` once a charge the bank refused although the money moved waits for a person, and `PENDING` otherwise, also for a top-up the ledger refused. The list reads only the database of wallet-service and asks money-service nothing. A top-up money-service started is listed with the status the copy of 0.20.0 or 0.21.0 kept of it, and nothing copies one any more. It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, and a request without the mark of the site passes.

`topUps[].refusalCode` is the code the bank refused the top-up with, from the check of the account, the charge or the inquiry about a charge that was not answered. A code this release does not know is answered as `OTHER`. It is `null` when the bank refused nothing or gave no code, for every top-up money-service started, and for one that wallet-service 0.22.0 ran or ended. It says why the bank refused and not how the top-up ended: a top-up the bank refused although the money moved keeps its code after a person settled it, also as `SUCCEEDED`. An older wallet-service answers no such field, and a reader takes that as `null`.

It pages as the route of money-service did: `size`, 1 to 200 and 50 when it is not sent, and `before`, the `nextBefore` of the page before. It answers `topUps` and `nextBefore`, null on the last page. Another `size` or `before`, one sent twice, or `after` answers 400 `INVALID_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextBefore` | `string` |
| `topUps` | `list of object` |
| `topUps[].amount` | `int64` |
| `topUps[].refusalCode` | `one of NO_SUCH_ACCOUNT, ACCOUNT_SUSPENDED, LIMIT_EXCEEDED, HOLDER_MISMATCH, COMPANY_ACCOUNT, BANK_ERROR, OTHER` |
| `topUps[].requestId` | `string` |
| `topUps[].requestedAt` | `instant` |
| `topUps[].status` | `one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED, CHARGE_REFUSED_BUT_MOVED` |

### GET `/wallet/approvals`

`GET /wallet/approvals` and `POST /wallet/approvals/{approvalId}/approve`, `/approve-as-admin`, `/refuse` and `/cancel` list and decide the requests of wallet-service, which are the resolutions of a top-up in review above what one person settles, see [`POST /wallet/reviews/{requestId}/resolve`](#post-walletreviewsrequestidresolve) and [Approval of an action on money](services.md#approval-of-an-action-on-money). They take and answer what [`GET /money/approvals`](#get-moneyapprovals) and its four routes do, and the list pages with `size` and `before` only.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `approvals` | `list of object` |
| `approvals[].action` | `string` |
| `approvals[].amount` | `int64` |
| `approvals[].approvalId` | `int64` |
| `approvals[].decisions` | `list of object` |
| `approvals[].decisions[].decidedAt` | `instant` |
| `approvals[].decisions[].decision` | `one of REQUESTED, APPROVED, APPROVED_AS_ADMIN, REFUSED, CANCELLED, EXPIRED, OVERTAKEN, CARRIED_OUT` |
| `approvals[].decisions[].reason` | `string` |
| `approvals[].decisions[].reasonCode` | `string` |
| `approvals[].decisions[].reference` | `string` |
| `approvals[].decisions[].staff` | `string` |
| `approvals[].detail` | `object` |
| `approvals[].needed` | `one of ALONE, SECOND_PERSON, SECOND_PERSON_AND_ADMIN` |
| `approvals[].outcome` | `string` |
| `approvals[].reason` | `string` |
| `approvals[].reasonCode` | `string` |
| `approvals[].reference` | `string` |
| `approvals[].requestedAt` | `instant` |
| `approvals[].requestedBy` | `string` |
| `approvals[].status` | `one of WAITING, APPROVED, CARRIED_OUT, REFUSED, CANCELLED, EXPIRED, OVERTAKEN` |
| `approvals[].subject` | `string` |
| `approvals[].why` | `one of AMOUNT, ALONE_LIMIT_REACHED, ALONE_BOOK_UNANSWERED` |
| `nextBefore` | `int64` |

### GET `/wallet/jobs`

`GET /wallet/jobs` lists the scheduled jobs of wallet-service, which is one: `check-top-ups-against-the-ledger`, the [check against the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger), decision [0260](decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md). Each job is answered as by [`GET /wallet/jobs/{name}`](#get-walletjobsname). The Scheduled jobs page of the admin console reads it every 15 seconds, and shows the jobs of the services that answered when another did not.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `jobs` | `list of object` |
| `jobs[].lastRun` | `object, null` |
| `jobs[].lastRun.endedAt` | `instant` |
| `jobs[].lastRun.failure` | `string` |
| `jobs[].lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `jobs[].lastRun.runId` | `int64` |
| `jobs[].lastRun.startedAt` | `instant` |
| `jobs[].lastRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].lastRun.stopped` | `boolean` |
| `jobs[].name` | `string` |
| `jobs[].nextSlotAt` | `instant` |
| `jobs[].offsetSeconds` | `int64` |
| `jobs[].openRun` | `object, null` |
| `jobs[].openRun.leasedBy` | `string` |
| `jobs[].openRun.leasedUntil` | `instant` |
| `jobs[].openRun.movedAt` | `instant` |
| `jobs[].openRun.runId` | `int64` |
| `jobs[].openRun.startedAt` | `instant` |
| `jobs[].openRun.startedBy` | `one of TIMER, STAFF` |
| `jobs[].openRun.stopAskedByChange` | `int64` |
| `jobs[].overdueSlotAt` | `instant, null` |
| `jobs[].paused` | `object, null` |
| `jobs[].paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].paused.changeId` | `int64` |
| `jobs[].paused.changedAt` | `instant` |
| `jobs[].paused.pausedUntil` | `instant` |
| `jobs[].paused.reason` | `string` |
| `jobs[].paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].paused.reference` | `string` |
| `jobs[].paused.requestKey` | `string` |
| `jobs[].paused.staff` | `string` |
| `jobs[].paused.withdrewChange` | `int64` |
| `jobs[].periodSeconds` | `int64` |
| `jobs[].readAt` | `instant` |
| `jobs[].runAsked` | `object, null` |
| `jobs[].runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `jobs[].runAsked.changeId` | `int64` |
| `jobs[].runAsked.changedAt` | `instant` |
| `jobs[].runAsked.pausedUntil` | `instant` |
| `jobs[].runAsked.reason` | `string` |
| `jobs[].runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `jobs[].runAsked.reference` | `string` |
| `jobs[].runAsked.requestKey` | `string` |
| `jobs[].runAsked.staff` | `string` |
| `jobs[].runAsked.withdrewChange` | `int64` |
| `jobs[].states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### GET `/wallet/jobs/{name}`

`GET /wallet/jobs/{name}` answers one scheduled job with what it does at `readAt`, the clock of the database, read in one snapshot. Nothing of it is stored as a state. `periodSeconds` and `offsetSeconds` are its schedule: one run starts in each period of the clock, at the first look after the offset, and `nextSlotAt` is when the next period begins.

`states` holds `PAUSED` while a pause is in force, with the change in `paused`, and beside it at most one of the others. With an open run, `openRun`: `STOPPING` when a pause asked it to stop, `stopAskedByChange`, else `RUNNING` while an instance holds its lease, else `STALLED` when it did not move for 600 seconds, else `WAITING`. Without one: `RUN_ASKED` when a staff member asked for a run that has not begun, with the change in `runAsked`, else `IDLE` when the job is not paused and not overdue. `OVERDUE` stands, also beside `RUN_ASKED`, when the job is not paused, the run before started before the slot of now, and that slot began 600 seconds ago or longer, or half of `periodSeconds` ago when that is less. `overdueSlotAt` is when that slot began, and null otherwise. A job that never ran is not overdue, and neither is a slot in which a pause or a run ended, because a start in that slot may have been turned away. `lastRun` is the run that ended last, also while another is open, and null before the first: `result` is `PASS`, `MISMATCH` or `INCOMPLETE` for a check against the ledger and `DONE`, `STOPPED` or `FAILED` for the deletion of money-query-service, `stopped` says that a pause or the end of its process cut the run, and `failure` holds what failed and is null unless `result` is `FAILED`. `STALLED` and `OVERDUE` are words for a reader and nothing acts on them. `STOPPING` stays until the run ended, also after a resume. `staff` of a change is null for a caller that is not the admin console.

It answers 404 `JOB_NOT_FOUND` for a name wallet-service runs no job under.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `lastRun` | `object, null` |
| `lastRun.endedAt` | `instant` |
| `lastRun.failure` | `string` |
| `lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `lastRun.runId` | `int64` |
| `lastRun.startedAt` | `instant` |
| `lastRun.startedBy` | `one of TIMER, STAFF` |
| `lastRun.stopped` | `boolean` |
| `name` | `string` |
| `nextSlotAt` | `instant` |
| `offsetSeconds` | `int64` |
| `openRun` | `object, null` |
| `openRun.leasedBy` | `string` |
| `openRun.leasedUntil` | `instant` |
| `openRun.movedAt` | `instant` |
| `openRun.runId` | `int64` |
| `openRun.startedAt` | `instant` |
| `openRun.startedBy` | `one of TIMER, STAFF` |
| `openRun.stopAskedByChange` | `int64` |
| `overdueSlotAt` | `instant, null` |
| `paused` | `object, null` |
| `paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `paused.changeId` | `int64` |
| `paused.changedAt` | `instant` |
| `paused.pausedUntil` | `instant` |
| `paused.reason` | `string` |
| `paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `paused.reference` | `string` |
| `paused.requestKey` | `string` |
| `paused.staff` | `string` |
| `paused.withdrewChange` | `int64` |
| `periodSeconds` | `int64` |
| `readAt` | `instant` |
| `runAsked` | `object, null` |
| `runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `runAsked.changeId` | `int64` |
| `runAsked.changedAt` | `instant` |
| `runAsked.pausedUntil` | `instant` |
| `runAsked.reason` | `string` |
| `runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `runAsked.reference` | `string` |
| `runAsked.requestKey` | `string` |
| `runAsked.staff` | `string` |
| `runAsked.withdrewChange` | `int64` |
| `states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### GET `/wallet/jobs/{name}/changes`

`GET /wallet/jobs/{name}/changes` lists what staff did to the job, newest first: every `PAUSE`, `RESUME` and `RUN_NOW` with the reason, the reference, the key of the request and the time. `pausedUntil` is set on a `PAUSE`, and `withdrewChange` on a `PAUSE` that withdrew a run that was asked for. `staff` is null for a caller that is not the admin console. A request that was refused keeps no change. It answers 404 `JOB_NOT_FOUND` and 400 `INVALID_PAGE`.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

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
| `changes[].action` | `one of PAUSE, RESUME, RUN_NOW` |
| `changes[].changeId` | `int64` |
| `changes[].changedAt` | `instant` |
| `changes[].pausedUntil` | `instant` |
| `changes[].reason` | `string` |
| `changes[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `changes[].reference` | `string` |
| `changes[].requestKey` | `string` |
| `changes[].staff` | `string` |
| `changes[].withdrewChange` | `int64` |
| `nextBefore` | `int64` |

### GET `/wallet/ledger-findings`

`GET /wallet/ledger-findings` lists what the [check of the top-ups against the ledger](flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger) found, newest first, a page at a time. `state=open`, the default, lists what `WalletTopUpsDifferFromTheLedger` counts, `accepted` what a person accepted and that still shows the same, `not-compared` the top-ups a pass could not compare and `all` every finding, the cleared ones too. Another `state` answers 400 `INVALID_STATE`. `walletService` and `ledger` are what each side showed when a pass last saw the finding. For an `ENTRY_WITHOUT_A_TOP_UP`, `ledger` is every entry the last walk that reached the end of the journal saw under that id, also while a later walk goes on or after one was given up, and what the walks saw so far when none has reached the end yet. `lastAction` is the newest action on the finding and null when there is none, and names `staff` only to the admin console. A finding whose `state` is `OPEN` although its `lastAction` is an `ACCEPT` shows something else than what was accepted, which `lastAction` holds.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |
| `state` | `one of open, accepted, not-compared, all` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `findings` | `list of object` |
| `findings[].clearedAt` | `instant` |
| `findings[].clearedPassId` | `int64` |
| `findings[].findingId` | `int64` |
| `findings[].firstPassId` | `int64` |
| `findings[].firstSeenAt` | `instant` |
| `findings[].kind` | `one of MISSING, UNEXPECTED, MISMATCH, LEDGER_RECORDS_DISAGREE, WALLET_RECORDS_DISAGREE, NOT_COMPARED, ENTRY_WITHOUT_A_TOP_UP` |
| `findings[].lastAction` | `object, null` |
| `findings[].lastAction.actedAt` | `instant` |
| `findings[].lastAction.actionId` | `int64` |
| `findings[].lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `findings[].lastAction.ledger` | `string` |
| `findings[].lastAction.reason` | `string` |
| `findings[].lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `findings[].lastAction.reference` | `string` |
| `findings[].lastAction.staff` | `string` |
| `findings[].lastAction.walletService` | `string` |
| `findings[].lastPassId` | `int64` |
| `findings[].lastSeenAt` | `instant` |
| `findings[].ledger` | `string` |
| `findings[].passesSeen` | `int64` |
| `findings[].requestId` | `string` |
| `findings[].state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |
| `findings[].walletService` | `string` |
| `nextBefore` | `int64` |

### GET `/wallet/ledger-findings/{findingId}/actions`

`GET /wallet/ledger-findings/{findingId}/actions` lists every action on a finding, newest first, and names the staff member only to the admin console. An `ACCEPT` holds the `walletService` and the `ledger` it accepted, a `WITHDRAW` neither. An id no finding has answers 404 `FINDING_NOT_FOUND`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `before` | `int64` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `actions` | `list of object` |
| `actions[].actedAt` | `instant` |
| `actions[].actionId` | `int64` |
| `actions[].action` | `one of ACCEPT, WITHDRAW` |
| `actions[].ledger` | `string` |
| `actions[].reason` | `string` |
| `actions[].reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `actions[].reference` | `string` |
| `actions[].staff` | `string` |
| `actions[].walletService` | `string` |
| `nextBefore` | `int64` |

### GET `/wallet/ledger-passes`

`GET /wallet/ledger-passes` lists the passes of that check, newest first, with what each counted. An empty list of findings says nothing about the ledger unless a pass ended as `PASS` here, and the Top-up ledger check page of the admin console says which of the two it is. `result`, `findings` and `endedAt` are null while a pass runs. `findings` and `result` count an accepted finding like any other.

From 0.23.0 a pass reads the new entries of the journal, the listed top-ups and the open findings ([#899](https://github.com/chrysaor/jaypay-rs/issues/899)). `entriesFrom` is the place its walk started from and `entriesUntil` the end the ledger told, both transaction ids as text and null until the walk has them, or when the pass had no place to walk from. `walked` says that the walk reached that end and moved the place. `entriesNotAsked` is how many open `ENTRY_WITHOUT_A_TOP_UP` the pass could not ask the ledger about. `movedByAnotherBuild` says that a build that does not know these fields, such as 0.22.0, moved the pass, which then ends `INCOMPLETE`. `walkVerified` is true only on a pass that ended and showed everything it was to show, and false while a pass runs. `entriesWalked` counts the entries the walk read and `topUpsRead` the top-ups the pass compared, so both are small beside the journal and the top-ups of wallet-service, except on a pass that read old ones: the top-ups and the entries a pass reads in the lap are counted in the same fields.

`startedBy` says whether the timer or a staff member started the pass, `TIMER` or `STAFF`, and `askedByChange` names the request to run, a change of [`GET /wallet/jobs/{name}/changes`](#get-walletjobsnamechanges). `stopAskedByChange` names the pause that asked the pass to stop, also while it still runs, and `stopped` is true once such a pass ended `INCOMPLETE`.

`lap` is the lap over the old top-ups and the old entries the pass read from at its end, as the lap is now, and null on a pass that read none. `lapReadSince` is when the pass began to read it. `lap.reads` is `TOP_UPS` while the lap reads the top-ups and `ENTRIES` once it reads the journal. `lap.topUpsRead` and `lap.entriesRead` count what every pass read of it. `lap.endedAt` without `lap.givenUpBy` says that the lap read every top-up there was when it began and the journal up to the end the ledger told. `lap.givenUpBy` says why a lap ended before that, which is that the ledger went back. `lap.heldBy` is the answer of the ledger that kept the last step from moving the lap. `lap.afterTheLedgerWentBack` marks a lap that began when the pass gave its place up.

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
| `passes` | `list of object` |
| `passes[].askedByChange` | `int64` |
| `passes[].asksFailed` | `int32` |
| `passes[].differing` | `int64` |
| `passes[].endedAt` | `instant` |
| `passes[].entriesFrom` | `string` |
| `passes[].entriesNotAsked` | `int64` |
| `passes[].entriesOfTopUps` | `int64` |
| `passes[].entriesUntil` | `string` |
| `passes[].entriesWalked` | `int64` |
| `passes[].findings` | `int64` |
| `passes[].inProgress` | `int64` |
| `passes[].lap` | `object` |
| `passes[].lap.afterTheLedgerWentBack` | `boolean` |
| `passes[].lap.endedAt` | `instant` |
| `passes[].lap.entriesRead` | `int64` |
| `passes[].lap.givenUpBy` | `string` |
| `passes[].lap.heldBy` | `string` |
| `passes[].lap.lapId` | `int64` |
| `passes[].lap.movedAt` | `instant` |
| `passes[].lap.reads` | `one of TOP_UPS, ENTRIES` |
| `passes[].lap.startedAt` | `instant` |
| `passes[].lap.topUpsRead` | `int64` |
| `passes[].lapReadSince` | `instant` |
| `passes[].leasedBy` | `string` |
| `passes[].leasedUntil` | `instant` |
| `passes[].ledgerWentBack` | `boolean` |
| `passes[].matched` | `int64` |
| `passes[].movedAt` | `instant` |
| `passes[].movedByAnotherBuild` | `boolean` |
| `passes[].notCompared` | `int64` |
| `passes[].passId` | `int64` |
| `passes[].phase` | `one of WALKING, COMPARING, LOOKING_AGAIN, ENDED` |
| `passes[].refused` | `int64` |
| `passes[].result` | `one of PASS, MISMATCH, INCOMPLETE` |
| `passes[].startedAt` | `instant` |
| `passes[].startedBy` | `one of TIMER, STAFF` |
| `passes[].stopAskedByChange` | `int64` |
| `passes[].stopped` | `boolean` |
| `passes[].topUpsRead` | `int64` |
| `passes[].walkVerified` | `boolean` |
| `passes[].walked` | `boolean` |

### GET `/wallet/parked-records`

The records of `jaypay.ledger.entries` the reader of wallet-service parked because its handler does not take them, and how many there are. A record leaves the list when it is processed again or closed. The gateway does not route the three endpoints of the parked records of wallet-service, so an operator calls them on the service itself, see [runbooks/wallet-top-ups.md](runbooks/wallet-top-ups.md).

It pages and answers as [`GET /money/query/parked-records`](#get-moneyqueryparked-records) does.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Response body:

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `records` | `list of object` |
| `records[].error` | `string` |
| `records[].offset` | `int64` |
| `records[].parkedAt` | `string`, a time |
| `records[].partition` | `int32` |
| `records[].topic` | `string` |
| `records[].tries` | `int32`, how often the handler got the record |
| `records[].value` | `string`, the value of the record as text |
| `total` | `int64` |

### GET `/wallet/reviews`

`GET /wallet/reviews` lists the top-ups of wallet-service that wait for a person, the oldest first: the ones whose saga ended as `ReviewNeeded`, `status` `REVIEW_NEEDED` with `reason` and `attempts`, the refunds asked so far, and the ones the ledger refused, `status` `LEDGER_REFUSED` with the `step` and the `error` of the ledger, which no action here settles. Each has `actions`, every row of `top_up_review_action` for it, oldest first, `pending`, the action that began and has not ended with the staff member and the end of its lease, `approvalId`, the request that waits for a second person, and `refundSafety`, what the answers of the bank kept in `actions` say about the refund: `NEVER_REQUESTED`, `UNKNOWN`, `TERMINAL_NO_REFUND`, `ROLLBACK_COMPLETED` or `CONFLICT`. The states and what each allows are in [flow-states.md](flow-states.md#review-of-a-top-up-of-wallet-service). The Reviews page of the admin console reads it.

It pages as every queue of work does, by `waitingSince` and then `requestId`, the oldest first so the top-up that waited longest is on the first page: `size`, 1 to 200 and 50 when it is not sent, and `after`, the `nextAfter` of the page before, an opaque mark of the time and the id of the last top-up. It answers `reviews`, `nextAfter`, null on the last page, and `total`, the top-ups of the whole queue. Another `size` or `after`, one sent twice, or `before` answers 400 `INVALID_QUEUE_PAGE`.

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `after` | `string` | no |
| `size` | `int32` | no |

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `nextAfter` | `string` |
| `reviews` | `list of object` |
| `reviews[].actions` | `list of object` |
| `reviews[].actions[].action` | `one of RESOLVE, ASK_AGAIN` |
| `reviews[].actions[].actedAt` | `instant` |
| `reviews[].actions[].approvalId` | `int64` |
| `reviews[].actions[].observed` | `one of REQUESTED, FINISHED, REFUSED, UNCONFIRMED, NOT_ANSWERED` |
| `reviews[].actions[].outcome` | `string` |
| `reviews[].actions[].reason` | `string` |
| `reviews[].actions[].reasonCode` | `string` |
| `reviews[].actions[].reference` | `string` |
| `reviews[].actions[].staff` | `string` |
| `reviews[].amount` | `int64` |
| `reviews[].approvalId` | `int64` |
| `reviews[].attempts` | `int32` |
| `reviews[].error` | `string` |
| `reviews[].membershipId` | `string` |
| `reviews[].pending` | `object` |
| `reviews[].pending.action` | `string` |
| `reviews[].pending.leasedUntil` | `instant` |
| `reviews[].pending.staff` | `string` |
| `reviews[].pending.startedAt` | `instant` |
| `reviews[].reason` | `one of CHARGE_REFUSED_BUT_MOVED, REFUND_REFUSED, REFUND_UNCONFIRMED` |
| `reviews[].refundSafety` | `one of NEVER_REQUESTED, UNKNOWN, TERMINAL_NO_REFUND, ROLLBACK_COMPLETED, CONFLICT` |
| `reviews[].requestId` | `string` |
| `reviews[].requestedAt` | `instant` |
| `reviews[].status` | `one of REVIEW_NEEDED, LEDGER_REFUSED` |
| `reviews[].step` | `string` |
| `reviews[].waitingSince` | `instant` |
| `total` | `int64` |

### GET `/wallet/reviews/{requestId}`

`GET /wallet/reviews/{requestId}` answers one top-up of the list with what the other sides hold now, for a person who looks into it, and changes nothing. `ledger` says whether the ledger keeps the top-up for wallet-service, with its status and amount there, `moneyService` whether money-service started a top-up with this `requestId`, with its status and amount, and `bank` what banking-service knows of the charge, `MOVED` with the amount that moved, `NOT_MOVED` or `UNKNOWN`. Each of the three is null when its service did not answer. `movedWithoutAnOwner` is true when the bank moved the money, the ledger keeps no money of the top-up for wallet-service, also not by the time money-service is asked, and money-service did not start it with the amount that moved or ended it as `FAILED`. A claim that is `PENDING` and a top-up that was voided keep no money. It is null while one of the three is. It answers 404 `TOP_UP_NOT_FOUND` for a `requestId` wallet-service does not know and 409 `NOT_IN_REVIEW` for a top-up that does not wait for a person.

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `actions[].actedAt` | `instant` |
| `actions[].action` | `one of RESOLVE, ASK_AGAIN` |
| `actions[].approvalId` | `int64` |
| `actions[].observed` | `one of REQUESTED, FINISHED, REFUSED, UNCONFIRMED, NOT_ANSWERED` |
| `actions[].outcome` | `string` |
| `actions[].reasonCode` | `string` |
| `actions[].reason` | `string` |
| `actions[].reference` | `string` |
| `actions[].staff` | `string` |
| `actions` | `list of object` |
| `amount` | `int64` |
| `approvalId` | `int64` |
| `attempts` | `int32` |
| `bank.amount` | `int64` |
| `bank.charge` | `one of MOVED, NOT_MOVED, UNKNOWN` |
| `bank` | `object` |
| `error` | `string` |
| `ledger.amount` | `int64` |
| `ledger.ownedByWalletService` | `boolean` |
| `ledger.status` | `string` |
| `ledger` | `object` |
| `membershipId` | `string` |
| `moneyService.amount` | `int64` |
| `moneyService.started` | `boolean` |
| `moneyService.status` | `string` |
| `moneyService` | `object` |
| `movedWithoutAnOwner` | `boolean` |
| `pending.action` | `string` |
| `pending.leasedUntil` | `instant` |
| `pending.staff` | `string` |
| `pending.startedAt` | `instant` |
| `pending` | `object` |
| `reason` | `one of CHARGE_REFUSED_BUT_MOVED, REFUND_REFUSED, REFUND_UNCONFIRMED` |
| `refundSafety` | `one of NEVER_REQUESTED, UNKNOWN, TERMINAL_NO_REFUND, ROLLBACK_COMPLETED, CONFLICT` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `status` | `one of REVIEW_NEEDED, LEDGER_REFUSED` |
| `step` | `string` |
| `waitingSince` | `instant` |

### POST `/money/increase-eda`

`POST /money/increase-eda` tops a wallet up from the registered bank account of the member and returns the wallet change.

The gateway sends `POST /api/money/money/increase-eda` of the customer site here since the handover, see decision [0168](decisions/archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md). The request and the answer have the shape money-service gave them: `requestId`, `targetMembershipId` and `amount`, answered 200 with `moneyChangingRequestId`, `moneyChangingType` `1`, `amount` and `moneyChangingResultStatus`, `0` for `PENDING`, `1` for `SUCCEEDED`, `2` for `FAILED`, `3` for `ROLLBACK_UNCONFIRMED` and `5` for `CHARGE_REFUSED_BUT_MOVED`, the statuses of `GET /money/top-ups/{membershipId}`. Other fields of the body are not read.

wallet-service reads the bank account the member registered from `GET /banking/account/{membershipId}` and starts the saga of [`POST /wallet/top-ups`](#post-wallettop-ups) with it, answering `0`. A member without a registered account, which banking-service answers with 404 `BANK_ACCOUNT_NOT_FOUND`, is refused with 409 `BANK_ACCOUNT_NOT_REGISTERED`: nothing is recorded, and the same request starts the top-up once an account is registered. When banking-service does not answer, or answers with neither an account nor that code, the request answers 503 `REGISTERED_ACCOUNT_NOT_CONFIRMED`, records nothing and starts no saga, and the same request sent again starts it once.

A repeat with the same `requestId`, member and amount starts nothing and answers the top-up with its status as it stands, and the same `requestId` with another member or amount answers 409 `REQUEST_ID_REUSED`. A `requestId` wallet-service knows answers before banking-service is asked. A `requestId` of a top-up money-service started, which the copy of 0.20.0 or 0.21.0 kept, answers as a repeat with the status of the copy, starts no saga and asks nobody. A `requestId` wallet-service does not know starts a top-up only after a read of money-service, before banking-service is asked: [`GET /ledger/request-ids/{requestId}`](#get-ledgerrequest-idsrequestid) has to answer `NONE` or `WALLET_TOP_UP`: a `requestId` the ledger used for another change or for a top-up of money-service answers 409 `REQUEST_ID_REUSED`, because the ledger would refuse its credit after the bank was charged, and one it answers `UNKNOWN` or `CONTRADICTORY` for, or does not answer, 503 `OLD_TOP_UP_NOT_CONFIRMED`. Nothing changed in each of them.

It answers 403 `NOT_YOUR_MEMBERSHIP` when a request of the customer site names another member or no member, 400 `INVALID_REQUEST_ID` for a `requestId` that is not 1 to 48 letters, digits, '-' or '_', where money-service took 64, 400 `INVALID_MEMBERSHIP_ID` and 400 `INVALID_AMOUNT` for an amount that is not a whole number from 1 to 10000000.

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `requestId` | `string` |
| `targetMembershipId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `moneyChangingRequestId` | `string` |
| `moneyChangingResultStatus` | `int32` |
| `moneyChangingType` | `int32` |

### POST `/wallet/approvals/{approvalId}/approve`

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

### POST `/wallet/approvals/{approvalId}/approve-as-admin`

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

### POST `/wallet/approvals/{approvalId}/cancel`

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

### POST `/wallet/approvals/{approvalId}/refuse`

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

### POST `/wallet/jobs/{name}/pause`

`POST /wallet/jobs/{name}/pause` keeps the job from starting a run until `until`, and only an admin may send it through the gateway. `until` is an instant after the clock of the database and at most seven days later: without one that can be read it answers 400 `INVALID_PAUSE_UNTIL`, and outside that range 400 `PAUSE_TOO_LONG`. A pause is over at `until` without a resume. It withdraws a run that was asked for and has not begun, which `change.withdrewChange` names, and asks the open run to stop: that run asks the ledger at most once more and ends `INCOMPLETE`, as `stopped` in [`GET /wallet/ledger-passes`](#get-walletledger-passes). A pause of a paused job is kept as a new pause with its own end. It moves no money and clears no finding. `until` belongs to the request, so the same key with another `until` is refused.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /wallet/jobs/{name}`](#get-walletjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |
| `until` | `instant` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/wallet/jobs/{name}/resume`

`POST /wallet/jobs/{name}/resume` ends the pause of the job before its time. It answers 409 `JOB_NOT_PAUSED` when no pause is in force, also when the end of one has passed. It starts nothing: the next look starts a run in a period in which none started. A run that a pause asked to stop is not taken up again, however soon the resume comes, and [`POST /wallet/jobs/{name}/run-now`](#post-walletjobsnamerun-now) asks for the run of that period.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /wallet/jobs/{name}`](#get-walletjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/wallet/jobs/{name}/run-now`

`POST /wallet/jobs/{name}/run-now` asks for one run of the job outside its schedule, which the next look of an instance starts, a minute later at most. It answers 409 `JOB_PAUSED` while a pause is in force and 409 `JOB_RUNNING` while a run is open, also one that was asked to stop and has not ended. When another request waits, it answers the change of that one and keeps nothing under its own key. The run it starts has `startedBy` `STAFF` and `askedByChange`, reads what the run of the timer reads, and moves no money.

It needs `reasonCode`, `reason` and `requestKey`, 1 to 100 characters that the caller makes up once for the action, and answers 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` or 400 `INVALID_REQUEST_KEY` without them, 403 `STAFF_NOT_NAMED` for a caller that names no staff member, and 404 `JOB_NOT_FOUND`. The same `requestKey` with the same action, reason, reference and staff member answers the change that was kept, so send the same body again when an answer was lost. With anything else it answers 409 `REQUEST_KEY_REUSED` and changes nothing. The answer is the change and the job as [`GET /wallet/jobs/{name}`](#get-walletjobsname) shows it afterwards.

Path parameters:

| Name | Type | Required |
| --- | --- | --- |
| `name` | `string` | yes |

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `requestKey` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `change` | `object` |
| `change.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `change.changeId` | `int64` |
| `change.changedAt` | `instant` |
| `change.pausedUntil` | `instant` |
| `change.reason` | `string` |
| `change.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `change.reference` | `string` |
| `change.requestKey` | `string` |
| `change.staff` | `string` |
| `change.withdrewChange` | `int64` |
| `job` | `object` |
| `job.lastRun` | `object, null` |
| `job.lastRun.endedAt` | `instant` |
| `job.lastRun.failure` | `string` |
| `job.lastRun.result` | `one of PASS, MISMATCH, INCOMPLETE, DONE, STOPPED, FAILED` |
| `job.lastRun.runId` | `int64` |
| `job.lastRun.startedAt` | `instant` |
| `job.lastRun.startedBy` | `one of TIMER, STAFF` |
| `job.lastRun.stopped` | `boolean` |
| `job.name` | `string` |
| `job.nextSlotAt` | `instant` |
| `job.offsetSeconds` | `int64` |
| `job.openRun` | `object, null` |
| `job.openRun.leasedBy` | `string` |
| `job.openRun.leasedUntil` | `instant` |
| `job.openRun.movedAt` | `instant` |
| `job.openRun.runId` | `int64` |
| `job.openRun.startedAt` | `instant` |
| `job.openRun.startedBy` | `one of TIMER, STAFF` |
| `job.openRun.stopAskedByChange` | `int64` |
| `job.overdueSlotAt` | `instant, null` |
| `job.paused` | `object, null` |
| `job.paused.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.paused.changeId` | `int64` |
| `job.paused.changedAt` | `instant` |
| `job.paused.pausedUntil` | `instant` |
| `job.paused.reason` | `string` |
| `job.paused.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.paused.reference` | `string` |
| `job.paused.requestKey` | `string` |
| `job.paused.staff` | `string` |
| `job.paused.withdrewChange` | `int64` |
| `job.periodSeconds` | `int64` |
| `job.readAt` | `instant` |
| `job.runAsked` | `object, null` |
| `job.runAsked.action` | `one of PAUSE, RESUME, RUN_NOW` |
| `job.runAsked.changeId` | `int64` |
| `job.runAsked.changedAt` | `instant` |
| `job.runAsked.pausedUntil` | `instant` |
| `job.runAsked.reason` | `string` |
| `job.runAsked.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `job.runAsked.reference` | `string` |
| `job.runAsked.requestKey` | `string` |
| `job.runAsked.staff` | `string` |
| `job.runAsked.withdrewChange` | `int64` |
| `job.states` | `list of one of PAUSED, STOPPING, RUNNING, WAITING, STALLED, RUN_ASKED, OVERDUE, IDLE` |

### POST `/wallet/ledger-findings/{findingId}/accept`

The Top-up ledger check page of the admin console sends it. `POST /wallet/ledger-findings/{findingId}/accept` records that a person looked at the difference a finding shows and leaves it as it is, with `reasonCode`, `reason` and `reference`, where the evidence is kept, and answers the finding. Without `reference` it answers 400 `EVIDENCE_REQUIRED`. It moves no money and changes no top-up, no finding and no pass. `walletService` and `ledger` are the values of the finding as `GET /wallet/ledger-findings` showed them. When the finding shows something else by now, it answers 409 `FINDING_CHANGED` and keeps nothing. The finding counts again for `WalletTopUpsDifferFromTheLedger` as soon as a pass sees it with another value, an entry without a top-up at the end of the walk that saw other entries.

It answers 404 `FINDING_NOT_FOUND` for an id no finding has, 409 `FINDING_CLEARED` for a cleared finding, 409 `FINDING_NOT_ACCEPTABLE` for a top-up that was not compared and for an entry without a top-up that no walk that reached the end of the journal has shown yet, 409 `FINDING_EVIDENCE_CUT` when `walletService` reached 2,000 characters or `ledger` 4,000, and 409 `FINDING_ALREADY_ACCEPTED` when the finding is accepted as it is, also for a repeat of a request whose answer was lost.

Request body: `object`

| Field | Type |
| --- | --- |
| `ledger` | `string` |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |
| `walletService` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of MISSING, UNEXPECTED, MISMATCH, LEDGER_RECORDS_DISAGREE, WALLET_RECORDS_DISAGREE, NOT_COMPARED, ENTRY_WITHOUT_A_TOP_UP` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.staff` | `string` |
| `lastAction.walletService` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `passesSeen` | `int64` |
| `requestId` | `string` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |
| `walletService` | `string` |

### POST `/wallet/ledger-findings/{findingId}/withdraw`

`POST /wallet/ledger-findings/{findingId}/withdraw` takes the acceptance of a finding back with `reasonCode` and `reason`, so that the finding counts again, and answers the finding. The acceptance stays in the list of the actions. It answers 409 `FINDING_NOT_ACCEPTED` when the last action on the finding is not an acceptance, and 404 `FINDING_NOT_FOUND` and 409 `FINDING_CLEARED` as [`accept`](#post-walletledger-findingsfindingidaccept) does.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `clearedAt` | `instant` |
| `clearedPassId` | `int64` |
| `findingId` | `int64` |
| `firstPassId` | `int64` |
| `firstSeenAt` | `instant` |
| `kind` | `one of MISSING, UNEXPECTED, MISMATCH, LEDGER_RECORDS_DISAGREE, WALLET_RECORDS_DISAGREE, NOT_COMPARED, ENTRY_WITHOUT_A_TOP_UP` |
| `lastAction` | `object, null` |
| `lastAction.actedAt` | `instant` |
| `lastAction.actionId` | `int64` |
| `lastAction.action` | `one of ACCEPT, WITHDRAW` |
| `lastAction.ledger` | `string` |
| `lastAction.reason` | `string` |
| `lastAction.reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `lastAction.reference` | `string` |
| `lastAction.staff` | `string` |
| `lastAction.walletService` | `string` |
| `lastPassId` | `int64` |
| `lastSeenAt` | `instant` |
| `ledger` | `string` |
| `passesSeen` | `int64` |
| `requestId` | `string` |
| `state` | `one of OPEN, ACCEPTED, NOT_COMPARED, CLEARED` |
| `walletService` | `string` |

### POST `/wallet/parked-records/{topic}/{partition}/{offset}/close`

A staff member ends a parked record without processing it. The staff member is the header `X-JayPay-Staff`. The row stays, with the name, the reason and the evidence.

The request body and the response body are those of `process-again` below, with `endedHow` `CLOSED`.

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN` for a record that was processed again or closed before.

### POST `/wallet/parked-records/{topic}/{partition}/{offset}/process-again`

A staff member hands a parked record to its handler again. A fact that was taken before moves no top-up again, because its event id is in the inbox, and a fact a top-up no longer waits for moves nothing. When the handler takes it, the record leaves the list. When it does not, the row keeps the new error and one more try.

Request body:

| Field | Type |
| --- | --- |
| `reason` | `string`, 1 to 1000 characters |
| `reasonCode` | `string`: `SYSTEM_FAULT`, `CONFIRMED_WITH_THE_OTHER_SIDE`, `CUSTOMER_REQUEST` or `OTHER` |
| `reference` | `string`, up to 200 characters, optional |

Response body:

| Field | Type |
| --- | --- |
| `endedBy` | `string` |
| `endedHow` | `string`: `PROCESSED` |
| `offset` | `int64` |
| `partition` | `int32` |
| `topic` | `string` |

Errors: 400 `REVIEW_REASON_REQUIRED` or `REVIEW_REASON_CODE_UNKNOWN`, 403 `STAFF_NOT_NAMED`, 404 `RECORD_NOT_PARKED`, 409 `RECORD_NOT_OPEN`, 409 `RECORD_STILL_REFUSED` when the handler still does not take the record.

### POST `/wallet/reviews/{requestId}/ask-again`

`POST /wallet/reviews/{requestId}/ask-again` asks the bank once more to refund a top-up in review whose refund is not known, with `reasonCode` and `reason`. It records that it began in `top_up_review_pending` and adds a row `REQUESTED` to `top_up_review_action` before it calls the bank, and adds what the bank answered whatever became of the top-up meanwhile: `outcome` is `FINISHED`, `REFUSED`, `UNCONFIRMED` or `NOT_ANSWERED`. Once the answers kept say that the refund finished, it releases what the ledger holds and the top-up ends as `FAILED`; otherwise the top-up stays in review with one more attempt. It answers 503 `NOT_CONFIRMED` when the bank did not answer, with the attempt kept, 409 `REFUND_NOT_RELEASED` when the bank finished the refund and the ledger did not release the money, after which the same request finishes it and 409 `REFUND_EVIDENCE_CONFLICTS` when the answers conflict. It also takes a top-up whose charge the bank refused although the money moved: from then on a refund was asked for, and the top-up is resolved by what the bank says of it. A top-up that is not in the list of the reviews, or that the ledger refused, answers 409 `NOT_IN_REVIEW`. While another action on the top-up holds its lease, 5 minutes, it answers 409 `REVIEW_ACTION_RUNNING`, and after that lease only the same action takes its place: another one answers 409 `REVIEW_ACTION_NOT_FINISHED`.

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |
| `reasonCode` | `one of SYSTEM_FAULT, CONFIRMED_WITH_THE_OTHER_SIDE, CUSTOMER_REQUEST, OTHER` |
| `reference` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `action` | `one of RESOLVE, ASK_AGAIN` |
| `attempts` | `int32` |
| `outcome` | `string` |
| `requestId` | `string` |
| `status` | `one of SUCCEEDED, FAILED, REVIEW_NEEDED` |

### POST `/wallet/reviews/{requestId}/resolve`

`POST /wallet/reviews/{requestId}/resolve` settles a top-up in review as `CHARGED`, which credits what the ledger holds to the wallet, or as `REFUNDED`, which releases it, with `reasonCode`, `reason` and `reference`, where the evidence is kept. Without `reference` it answers 400 `REVIEW_REFERENCE_REQUIRED`, and another `outcome` answers 400 `INVALID_OUTCOME`. What it allows follows from what the bank said, by the rule money-service uses, see [flow-states.md](flow-states.md#review-of-a-top-up-of-wallet-service): `CHARGED` asks banking-service about the charge first and answers 409 `CHARGE_NOT_CONFIRMED` or `CHARGE_OF_ANOTHER_AMOUNT` unless the bank confirms that the amount of the top-up moved, 409 `REFUNDED_BY_THE_BANK` once the bank finished the refund, and both outcomes answer 409 `REFUND_NOT_SETTLED` while the refund is not known and 409 `REFUND_EVIDENCE_CONFLICTS` when the answers conflict. The rule is applied before an approval is asked for and again in the transaction that begins the action. Above `APPROVAL_SECOND_PERSON_ABOVE`, or past what the staff member settled alone today, it answers 202 with the approval request and changes nothing until a second person approves it under [`/wallet/approvals`](#get-walletapprovals); then the worker carries it out by the same rule. A top-up the ledger does not keep for wallet-service answers 409 `TOP_UP_OWNED_ELSEWHERE`, one the ledger does not hold 409 `NOT_HELD_ON_THE_LEDGER`, and a refusal of the ledger its code with 409. The leases answer as in [`ask-again`](#post-walletreviewsrequestidask-again). No database transaction is open while the bank or the ledger is called.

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
| `action` | `one of RESOLVE, ASK_AGAIN` |
| `attempts` | `int32` |
| `outcome` | `string` |
| `requestId` | `string` |
| `status` | `one of SUCCEEDED, FAILED` |

### POST `/wallet/top-ups`

`POST /wallet/top-ups` starts a top-up in the saga of wallet-service and answers at once with the top-up and its status.

`POST /wallet/top-ups` starts the saga of a top-up under `requestId`, the identity of the top-up, see decision [0147](decisions/archive/0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md), and answers 200 with the status `PENDING`. The saga checks the member and account, [claims the request id on the ledger](#post-ledgertop-upsrequestidclaim), charges the account, and credits the wallet. A failed claim for a request id another flow owns ends the top-up as `FAILED` without a bank charge. The gateway does not route it: a customer starts a top-up through `POST /money/increase-eda`, which reads the account the member registered. A `requestId` wallet-service does not know is asked of money-service first, as on that route: one of a top-up money-service started, or one the ledger used for another change, answers 409 `REQUEST_ID_REUSED`, and while the ledger does not say what it used the `requestId` for, the request answers 503 `OLD_TOP_UP_NOT_CONFIRMED` and nothing changed. A repeat with the same `requestId` and the same order starts nothing and answers the first top-up with its status as it stands: `PENDING` while it runs, `SUCCEEDED` once the wallet is credited, `FAILED` once it ended without money moved or with the charge refunded, `REVIEW_NEEDED` when a person settles it and `LEDGER_REFUSED` when the ledger refused a step. The same `requestId` with another member, amount, bank or account answers 409 `REQUEST_ID_REUSED` and changes nothing. Requests with the same `requestId` at once, also on several instances, start one top-up. A `requestId` that is not 1 to 48 letters, digits, '-' or '_', the longest that banking-service takes for a charge and its refund, answers 400 `INVALID_REQUEST_ID`, a `membershipId` that is not a member number 400 `INVALID_MEMBERSHIP_ID`, an amount that is not from 1 to 10000000 400 `INVALID_AMOUNT`, and a missing or blank `bankName` or `bankAccountNumber` 400 `INVALID_BANK_ACCOUNT`.

Request body: `object`

| Field | Type |
| --- | --- |
| `amount` | `decimal` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `membershipId` | `string` |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `amount` | `int64` |
| `membershipId` | `string` |
| `requestId` | `string` |
| `status` | `one of PENDING, SUCCEEDED, FAILED, REVIEW_NEEDED, LEDGER_REFUSED` |
