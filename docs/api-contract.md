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

The two endpoints under `/banking/firmbanking/recharge` exist only in the Rust version of banking-service. They take the place of the Axon commands `RequestFirmBankingCommand` and `RollbackFirmBankingRequestCommand` of the top-up saga, the Rust version of money-service calls them from the saga behind `POST /money/increase-eda`, the gateway does not route them, and `make contract` did not generate them, so they were added by hand with that service. `POST /money/increase/void` and `POST /banking/firmbanking/void` also exist only in the Rust version: remittance-service calls them before a refund by hand, and the gateway does not route them. `POST /banking/firmbanking/close-as-not-paid` exists only in the Rust version too, remittance-service calls it when a person closes a remittance as not paid and the bank does not answer the cancel, and the gateway does not route it. `POST /banking/firmbanking/inquire` exists only in the Rust version too, remittance-service calls it before it sends a transfer again or refunds one, and the gateway does not route it. `POST /remittance/reviews/{remittanceId}/confirm-bank-mismatch` and the fields `reviewReason`, `bankAnswer`, `bankAnsweredAt`, `bankProcessingSince`, `refusalCode`, `refusalMessage` and `bankAnswerMismatch` of `GET /remittance/reviews` came with the inquiry of a remittance in the Rust version. `POST /remittance/reviews/{remittanceId}/close-as-paid` and `/close-as-not-paid` with the field `outcome` of their answer, `POST /remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid`, the field `bankUnreachedSince`, the reasons `BANK_NOT_REACHED` and `REFUNDED_BUT_PAID` and the state `REFUNDED` of `GET /remittance/reviews` came with the closing of a remittance by hand in the Rust version, and were added by hand. The fields `bankDecision`, `moneyMoved`, `refusalCode` and `refusalMessage` of the answer of `POST /banking/firmbanking/request` were added by the Rust version, and the Java version does not answer them. The same holds for the seven endpoints of payment-service under `/merchants/{merchantId}/api-keys`, `/checkout/sessions` and `/payment/checkout`, which came with the checkout sessions of the Rust version. `POST /checkout/sessions` and `GET /checkout/sessions/{sessionId}` read the API key of the merchant from the header `Authorization: Bearer <key>`.

| Service | Method | Path |
| --- | --- | --- |
| banking-service | GET | `/banking/account/{membershipId}` |
| banking-service | POST | `/banking/account/register` |
| banking-service | POST | `/banking/account/register-eda` |
| banking-service | POST | `/banking/firmbanking/close-as-not-paid` |
| banking-service | POST | `/banking/firmbanking/inquire` |
| banking-service | POST | `/banking/firmbanking/recharge` |
| banking-service | POST | `/banking/firmbanking/recharge/rollback` |
| banking-service | POST | `/banking/firmbanking/request` |
| banking-service | POST | `/banking/firmbanking/void` |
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
| money-service | GET | `/ledger/reconciliation` |
| money-service | GET | `/money/top-ups/{membershipId}` |
| money-service | POST | `/ledger/payouts` |
| money-service | POST | `/ledger/payouts/confirm` |
| money-service | POST | `/ledger/transfers/confirm` |
| money-service | POST | `/money/create-member-money` |
| money-service | POST | `/money/decrease` |
| money-service | POST | `/money/increase` |
| money-service | POST | `/money/increase-eda` |
| money-service | POST | `/money/increase/void` |
| money-service | POST | `/money/member-money` |
| money-service | POST | `/money/refund` |
| payment-service | DELETE | `/merchants/{merchantId}/api-keys/{keyId}` |
| payment-service | GET | `/checkout/sessions/{sessionId}` |
| payment-service | GET | `/merchants/{merchantId}` |
| payment-service | GET | `/merchants/{merchantId}/api-keys` |
| payment-service | GET | `/payment/checkout/{sessionId}` |
| payment-service | GET | `/payment/history/{membershipId}` |
| payment-service | GET | `/payment/normal-status` |
| payment-service | GET | `/payment/reviews` |
| payment-service | GET | `/settlement/payout-stop` |
| payment-service | POST | `/checkout/sessions` |
| payment-service | POST | `/merchants/{merchantId}/api-keys` |
| payment-service | POST | `/payment/checkout/{sessionId}/approve` |
| payment-service | POST | `/payment/finish-settlement` |
| payment-service | POST | `/payment/request` |
| payment-service | POST | `/payment/reviews/{paymentId}/retry` |
| payment-service | POST | `/settlement/payout-stop/lift` |
| payment-service | PUT | `/merchants/{merchantId}` |
| remittance-service | GET | `/remittance/reviews` |
| remittance-service | GET | `/remittance/{membershipId}` |
| remittance-service | POST | `/remittance/request` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/acknowledge-refunded-but-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-not-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/close-as-paid` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/confirm-bank-mismatch` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/refund` |
| remittance-service | POST | `/remittance/reviews/{remittanceId}/retry` |

56 endpoints.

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

### POST `/banking/firmbanking/close-as-not-paid`

Request body: `object`

| Field | Type |
| --- | --- |
| `requestId` | `string` |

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
| `requestId` | `string` |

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
| `merchantId` | `string` |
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

Request body: none

Response body: `object`

| Field | Type |
| --- | --- |
| `createdAt` | `instant` |
| `key` | `string` |
| `keyId` | `int64` |
| `prefix` | `string` |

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

## remittance-service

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
| `[].refusalCode` | `string` |
| `[].refusalMessage` | `string` |
| `[].remittanceId` | `string` |
| `[].requestId` | `string` |
| `[].requestedAt` | `instant` |
| `[].reviewReason` | `one of REFUNDED_BUT_PAID, SWEEP_GAVE_UP, BANK_STILL_PROCESSING, BANK_NOT_REACHED, BANK_ANSWER_MISMATCH` |
| `[].state` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, REFUNDING, REFUNDED` |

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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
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
| `remittanceStatus` | `one of REQUESTED, DEBITED, TRANSFERRING, COMPLETED, FAILED, REFUNDING, REFUNDED` |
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
