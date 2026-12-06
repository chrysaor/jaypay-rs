# API contract

The endpoints of the Java version 0.9.0, which `make contract` generated from its controllers. Every service in this repository answers them the same way, whether it runs the Java image or the Rust code, and the smoke and end-to-end tests check that. Change this file by hand only together with the service that changes the endpoint. It lists every HTTP endpoint with its query parameters and the fields of its request and response bodies, as a caller sees them in JSON. The names in braces in a path are path variables.

| Type | In JSON |
| --- | --- |
| `string` | a string |
| `boolean` | `true` or `false` |
| `int32` | an integer from -2147483648 to 2147483647 |
| `int64` | an integer from -9223372036854775808 to 9223372036854775807 |
| `decimal` | a number, read without rounding |
| `instant` | a string with a UTC time in ISO 8601 and 0, 3, 6 or 9 digits of fraction, such as `2026-11-30T09:15:00.123456Z` |
| `one of A, B` | a string that is one of the names |
| `object` | an object, with its fields in the rows that follow as `name.field` |
| `list of T` | an array of T, with the fields of its items as `name[].field` |

The contract does not say which fields may be missing or null, and it leaves out status codes, error bodies and headers.

The two endpoints under `/banking/firmbanking/recharge` exist only in the Rust version of banking-service. They take the place of the Axon commands `RequestFirmBankingCommand` and `RollbackFirmBankingRequestCommand` of the top-up saga, the Rust version of money-service calls them from the saga behind `POST /money/increase-eda`, the gateway does not route them, and `make contract` did not generate them, so they were added by hand with that service. The same holds for the seven endpoints of payment-service under `/merchants/{merchantId}/api-keys`, `/checkout/sessions` and `/payment/checkout`, which came with the checkout sessions of the Rust version. `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` read the API key of the merchant from the header `Authorization: Bearer <key>`. The three endpoints `GET /merchants/{merchantId}/payments`, `.../payments/summary` and `.../payouts` came with the reads of a merchant of the Rust version. They and `GET /merchants/{merchantId}` answer the merchant that sends its own API key as `Authorization: Bearer <key>`, the member that the customer site signed in as that merchant, and staff, and refuse any other merchant, see decision 0064. `GET /merchants/{merchantId}/reconciliation` came with the reconciliation of each merchant and answers the same callers. The other three endpoints of that reconciliation, `GET /ledger/merchants` of money-service, which only payment-service calls and the gateway does not route, and `GET /settlement/merchant-reconciliation` and `POST /settlement/merchant-reconciliation/{merchantId}/reconcile-again` of payment-service, which only staff reach, were added by hand with it, see decision 0068. The refunds added seven endpoints by hand: `POST /ledger/refunds` of money-service, which only payment-service calls, and `POST` and `GET /payments/{paymentId}/refunds`, `GET /merchants/{merchantId}/refunds`, `GET /settlement/refunds` and the two actions under `/settlement/refunds/{refundId}` of payment-service. `POST /payments/{paymentId}/refunds` requires the header `Idempotency-Key`, and it and `GET /payments/{paymentId}/refunds` answer the merchant of the payment with its API key and staff with `X-JayPay-Staff`, see decision 0070. `GET /merchants/{merchantId}/payments` and `.../payments/summary` added the refund fields. Paying out after a refund added `GET /settlement/negative-balances` of payment-service by hand, which only staff reach, the field `offset` of `POST /ledger/payouts`, `afterPayout` of `POST /ledger/refunds` and of every refund, `receivable` of `GET /ledger/merchants` and of the summary of a merchant, `merchantReceivables` of the reconciliation of the ledger, and `size` and `before` of `GET /payments/{paymentId}/refunds`, see decision 0072. A list answers its newest rows first, at most `size`, 50 when it is not sent and 200 at most, and `nextBefore` is the `before` of the next page, or null on the last page. `from` and `to` are instants, `from` included and `to` not, and both are compared with `requestedAt`. The webhooks to merchants added ten endpoints of payment-service by hand: the three actions and the two reads under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries`, the resend of a delivery there, `GET /merchants/{merchantId}/statement`, which answers the same callers as the reads of a merchant with the scope `READ` of a key, and `GET /settlement/webhook-deliveries` and its resend, which only staff reach. The endpoints under `/merchants/{merchantId}/webhook-endpoints` and `/merchants/{merchantId}/webhook-deliveries` answer the merchant with an API key of the scope `WEBHOOK`, the member that the customer site signed in as that merchant, and staff. `signingSecret` is in the answer to the registration and to the rotation only, see decision 0074.

| Service | Method | Path |
| --- | --- | --- |
| banking-service | GET | `/banking/account/{membershipId}` |
| banking-service | POST | `/banking/account/register` |
| banking-service | POST | `/banking/account/register-eda` |
| banking-service | POST | `/banking/firmbanking/recharge` |
| banking-service | POST | `/banking/firmbanking/recharge/rollback` |
| banking-service | POST | `/banking/firmbanking/request` |
| banking-service | POST | `/banking/info` |
| event-flow-service | GET | `/flows` |
| event-flow-service | GET | `/flows/{flowType}/{flowId}` |
| membership-service | GET | `/memberships` |
| membership-service | GET | `/memberships/address/{addressName}` |
| membership-service | GET | `/memberships/merchants` |
| membership-service | GET | `/memberships/{membershipId}` |
| membership-service | GET | `/memberships/{membershipId}/name` |
| membership-service | POST | `/memberships` |
| membership-service | PUT | `/memberships/{membershipId}` |
| money-aggregation-service | POST | `/money/aggregation/get-money-sum-by-address` |
| money-query-service | GET | `/money/query/get-money-sum-by-address/{address}` |
| money-service | GET | `/ledger/merchants` |
| money-service | GET | `/ledger/reconciliation` |
| money-service | GET | `/money/top-ups/{membershipId}` |
| money-service | POST | `/ledger/payouts` |
| money-service | POST | `/ledger/payouts/confirm` |
| money-service | POST | `/ledger/refunds` |
| money-service | POST | `/ledger/transfers/confirm` |
| money-service | POST | `/money/create-member-money` |
| money-service | POST | `/money/decrease` |
| money-service | POST | `/money/increase` |
| money-service | POST | `/money/increase-eda` |
| money-service | POST | `/money/member-money` |
| money-service | POST | `/money/refund` |
| payment-service | DELETE | `/merchants/{merchantId}/api-keys/{keyId}` |
| payment-service | GET | `/checkout/sessions/{sessionId}` |
| payment-service | GET | `/merchants/{merchantId}` |
| payment-service | GET | `/merchants/{merchantId}/api-keys` |
| payment-service | GET | `/merchants/{merchantId}/payments` |
| payment-service | GET | `/merchants/{merchantId}/payments/summary` |
| payment-service | GET | `/merchants/{merchantId}/payouts` |
| payment-service | GET | `/merchants/{merchantId}/reconciliation` |
| payment-service | GET | `/merchants/{merchantId}/refund-controls` |
| payment-service | GET | `/merchants/{merchantId}/refund-controls/changes` |
| payment-service | GET | `/merchants/{merchantId}/refunds` |
| payment-service | GET | `/merchants/{merchantId}/statement` |
| payment-service | GET | `/merchants/{merchantId}/webhook-deliveries` |
| payment-service | GET | `/merchants/{merchantId}/webhook-endpoints` |
| payment-service | GET | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/changes` |
| payment-service | GET | `/payment/checkout/{sessionId}` |
| payment-service | GET | `/payment/history/{membershipId}` |
| payment-service | GET | `/payment/normal-status` |
| payment-service | GET | `/payment/reviews` |
| payment-service | GET | `/payments/{paymentId}/refunds` |
| payment-service | GET | `/settlement/merchant-reconciliation` |
| payment-service | GET | `/settlement/negative-balances` |
| payment-service | GET | `/settlement/payout-stop` |
| payment-service | GET | `/settlement/payouts` |
| payment-service | GET | `/settlement/refunds` |
| payment-service | GET | `/settlement/unpaid-payments` |
| payment-service | GET | `/settlement/webhook-deliveries` |
| payment-service | POST | `/checkout/sessions` |
| payment-service | POST | `/merchants/{merchantId}/api-keys` |
| payment-service | POST | `/merchants/{merchantId}/webhook-deliveries/{deliveryId}/resend` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/disable` |
| payment-service | POST | `/merchants/{merchantId}/webhook-endpoints/{endpointId}/rotate-signing-secret` |
| payment-service | POST | `/payment/checkout/{sessionId}/approve` |
| payment-service | POST | `/payment/finish-settlement` |
| payment-service | POST | `/payment/request` |
| payment-service | POST | `/payment/reviews/{paymentId}/retry` |
| payment-service | POST | `/payments/{paymentId}/refunds` |
| payment-service | POST | `/settlement/merchant-reconciliation/{merchantId}/reconcile-again` |
| payment-service | POST | `/settlement/payout-stop/lift` |
| payment-service | POST | `/settlement/payouts/{payoutId}/ask-again` |
| payment-service | POST | `/settlement/refunds/{refundId}/approve` |
| payment-service | POST | `/settlement/refunds/{refundId}/ask-again` |
| payment-service | POST | `/settlement/refunds/{refundId}/close` |
| payment-service | POST | `/settlement/refunds/{refundId}/refuse` |
| payment-service | POST | `/settlement/webhook-deliveries/{deliveryId}/resend` |
| payment-service | PUT | `/merchants/{merchantId}` |
| payment-service | PUT | `/merchants/{merchantId}/refund-controls` |
| remittance-service | GET | `/remittance/reviews` |
| remittance-service | GET | `/remittance/{membershipId}` |
| remittance-service | POST | `/remittance/request` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/retry` |

84 endpoints.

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

### POST `/banking/account/register`

Request body: `object`

| Field | Type |
| --- | --- |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `membershipId` | `string` |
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
| `valid` | `boolean` |

Response body: none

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

### PUT `/memberships/{membershipId}`

Request body: `object`

| Field | Type |
| --- | --- |
| `address` | `string` |
| `corp` | `boolean` |
| `email` | `string` |
| `membershipId` | `string` |
| `name` | `string` |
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
| `bank` | `int64` |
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
| `rechargeSuspense` | `object` |
| `rechargeSuspense.balance` | `int64` |
| `rechargeSuspense.items` | `int64` |
| `rechargeSuspense.oldestItemAgeSeconds` | `int64` |
| `unbalancedEntries` | `int64` |
| `walletBalances` | `int64` |
| `wallets` | `int64` |

### GET `/money/reviews`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].ageSeconds` | `int64` |
| `[].amount` | `int64` |
| `[].attempts` | `int32` |
| `[].lastError` | `string` |
| `[].membershipId` | `string` |
| `[].requestId` | `string` |
| `[].reviewNeededAt` | `instant` |
| `[].state` | `one of ROLLBACK_UNCONFIRMED` |

### GET `/money/top-ups/{membershipId}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].status` | `one of PENDING, SUCCEEDED, FAILED, ROLLBACK_UNCONFIRMED` |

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

### POST `/ledger/transfers/confirm`

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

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

Request body: none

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
| `payments[].unpaidReason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, NO_BANK_ACCOUNT, LEDGER_REFUSED, PAYOUT_UNCONFIRMED, PAYOUT_REFUSED, PAYOUT_NOT_SETTLED, NOT_TRIED` |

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
| `fees` | `int64` |
| `from` | `instant` |
| `merchantId` | `string` |
| `notPaidOut` | `int64` |
| `paidOut` | `int64` |
| `receivable` | `int64` |
| `refunds` | `int64` |
| `sales` | `int64` |
| `to` | `instant` |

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
| `payouts[].notPaidReason` | `one of PAYOUT_UNCONFIRMED, PAYOUT_REFUSED` |
| `payouts[].payments` | `list of object` |
| `payouts[].payments[].attempt` | `int32` |
| `payouts[].payments[].paymentId` | `int64` |
| `payouts[].payoutId` | `int64` |
| `payouts[].payoutStatus` | `one of UNCONFIRMED, PAID, REFUSED` |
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
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, STAFF` |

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
| `lines[].paymentId` | `int64` |
| `lines[].refundId` | `int64` |
| `merchantId` | `string` |
| `net` | `int64` |
| `refunds` | `int64` |
| `sales` | `int64` |
| `to` | `instant` |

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
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, STAFF` |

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
| `mismatches[].inFlight` | `int64` |
| `mismatches[].lastCheckedAt` | `instant` |
| `mismatches[].merchantId` | `string` |
| `mismatches[].mismatchId` | `int64` |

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

### GET `/settlement/payout-stop`

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `liftReason` | `string` |
| `liftedAt` | `instant` |
| `liftedBy` | `string` |
| `reason` | `string` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |

### GET `/settlement/payouts`

Query parameters:

| Name | Type | Required |
| --- | --- | --- |
| `status` | `string` | yes |

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].answeredAt` | `instant` |
| `[].attempt` | `int32` |
| `[].bankAccountNumber` | `string` |
| `[].bankName` | `string` |
| `[].lastAttempt` | `boolean` |
| `[].merchantId` | `string` |
| `[].paymentId` | `int64` |
| `[].paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `[].payoutId` | `int64` |
| `[].payoutStatus` | `one of UNCONFIRMED, PAID, REFUSED` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].waitingSeconds` | `int64` |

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
| `refunds[].payerId` | `string` |
| `refunds[].paymentId` | `int64` |
| `refunds[].reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `refunds[].reference` | `string` |
| `refunds[].refundId` | `int64` |
| `refunds[].refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refunds[].refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `refunds[].requestedAt` | `instant` |
| `refunds[].requester` | `string` |
| `refunds[].requesterKind` | `one of MERCHANT_KEY, STAFF` |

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
| `[].payoutStatus` | `one of UNCONFIRMED, PAID, REFUSED` |
| `[].reason` | `one of MERCHANT_SWITCHED_OFF, MERCHANT_NOT_RECONCILED, REFUND_IN_PROGRESS, MERCHANT_BALANCE_NEGATIVE, NO_BANK_ACCOUNT, LEDGER_REFUSED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_AMOUNT, PAYMENT_DEBIT_OF_ANOTHER_FEE, PAYOUT_UNCONFIRMED, PAYOUT_REFUSED, PAYOUT_NOT_SETTLED, NOT_TRIED` |
| `[].requestId` | `string` |
| `[].waitingSeconds` | `int64` |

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
| `returnUrl` | `string` |
| `sessionId` | `string` |
| `status` | `one of OPEN, PAID, FAILED, EXPIRED` |

### POST `/merchants/{merchantId}/api-keys`

Request body: `object`

| Field | Type |
| --- | --- |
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
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, STAFF` |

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
| `mismatches[].inFlight` | `int64` |
| `mismatches[].lastCheckedAt` | `instant` |
| `mismatches[].merchantId` | `string` |
| `mismatches[].mismatchId` | `int64` |
| `since` | `instant` |
| `status` | `one of NOT_CHECKED, RECONCILED, NOT_RECONCILED` |

### POST `/settlement/payout-stop/lift`

Request body: `object`

| Field | Type |
| --- | --- |
| `reason` | `string` |

Response body: `object`

| Field | Type |
| --- | --- |
| `liftReason` | `string` |
| `liftedAt` | `instant` |
| `liftedBy` | `string` |
| `reason` | `string` |
| `stopped` | `boolean` |
| `stoppedAt` | `instant` |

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
| `amount` | `int64` |
| `answeredAt` | `instant` |
| `attempt` | `int32` |
| `bankAccountNumber` | `string` |
| `bankName` | `string` |
| `lastAttempt` | `boolean` |
| `merchantId` | `string` |
| `paymentId` | `int64` |
| `paymentStatus` | `one of REQUESTED, PAID, FAILED, SETTLED` |
| `payoutId` | `int64` |
| `payoutStatus` | `one of UNCONFIRMED, PAID, REFUSED` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `waitingSeconds` | `int64` |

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
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, STAFF` |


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
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, STAFF` |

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
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, STAFF` |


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
| `payerId` | `string` |
| `paymentId` | `int64` |
| `reason` | `one of REQUESTED_BY_CUSTOMER, DUPLICATE, FRAUDULENT, MERCHANT_REQUEST` |
| `reference` | `string` |
| `refundId` | `int64` |
| `refundStatus` | `one of REQUESTED, AWAITING_APPROVAL, SUCCEEDED, REFUSED, NO_WALLET_TO_RECEIVE` |
| `refusalReason` | `one of PAYMENT_NOT_PAID, PAYOUT_STARTED, REFUND_WINDOW_EXPIRED, REFUND_LIMIT_REACHED, REFUND_OVER_THE_PAYMENT, REFUNDABLE_AMOUNT_CHANGED, PAYMENT_DEBIT_NOT_IN_LEDGER, PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT, PAYMENT_DEBIT_OF_ANOTHER_PAYER, PAYMENT_REFUNDED_OTHERWISE, LEDGER_REFUSED, CLOSED_BY_STAFF, REFUNDS_DISABLED, REFUND_EVIDENCE_REQUIRED, REFUSED_BY_APPROVER` |
| `requestedAt` | `instant` |
| `requester` | `string` |
| `requesterKind` | `one of MERCHANT_KEY, STAFF` |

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

Response body: `object`

| Field | Type |
| --- | --- |
| `feeRateBasisPoints` | `int32` |
| `merchantId` | `string` |
| `merchantStatus` | `one of ACTIVE, SUSPENDED` |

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

### GET `/remittance/reviews`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].ageSeconds` | `int64` |
| `[].amount` | `int64` |
| `[].attempts` | `int32` |
| `[].fromMembershipId` | `string` |
| `[].lastError` | `string` |
| `[].remittanceId` | `string` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].state` | `one of REQUESTED, DEBITED, TRANSFERRING, REFUNDING` |

### GET `/remittance/{membershipId}`

Request body: none

Response body: `list of object`

| Field | Type |
| --- | --- |
| `[].amount` | `int64` |
| `[].fromMembershipId` | `string` |
| `[].remittanceId` | `string` |
| `[].remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
| `[].remittanceType` | `int32` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].toBankAccountNumber` | `string` |
| `[].toBankName` | `string` |
| `[].toMembershipId` | `string` |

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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
| `remittanceType` | `int32` |
| `requestId` | `string` |
| `requestedAt` | `instant` |
| `toBankAccountNumber` | `string` |
| `toBankName` | `string` |
| `toMembershipId` | `string` |
