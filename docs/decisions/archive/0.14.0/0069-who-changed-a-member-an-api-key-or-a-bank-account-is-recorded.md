# 0069. Who changed a member, an API key or a bank account is recorded

## Release

0.14.0

## Status

accepted. [0076](../0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) takes over proving the name in `service`.

## Context

The owner decided on 2026-12-07 that every change records who made it. [0066](0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md) did so for the fee rate and the status of a merchant. [#292](https://github.com/chrysaor/jaypay-rs/issues/292) covers the rest: membership-service does not read `X-JayPay-Staff`, so an edit of a member by staff and making a member corporate keep no record of who did it, when or why; an API key keeps when it was created and revoked, not who did it; and the registration of a bank account keeps no time and no actor, so a payout before a change of the account cannot be told from one after it. The issue asks for a row in the transaction of each change with what changed, the value before and after where it is not secret, who did it and when, a reason for a change by staff, rows that cannot be changed or deleted, a history that staff reads in the admin console and that a member and a merchant read for themselves, a failing test first for each change, and a test that walks every route that changes data and fails when one writes no row.

## Options

What is recorded and when were set by the issue, the owner's decision and 0066, so only one way was recorded for them.

## Decision

- Three tables that only grow, each in the transaction of its change, with a trigger that refuses every update and delete:
  - `membership_change` of membership-service migration `0003`, one row for each field, `NAME`, `EMAIL`, `ADDRESS`, `VALID` or `CORP`, with the value before and after. The email is kept sealed as the member's own is.
  - `bank_account_change` of banking-service migration `0006`, with the registered account before and after by its id, so no account number is copied.
  - `merchant_api_key_change` of payment-service migration `0011`, with the key id and the action `ISSUED` or `REVOKED`, never the key or its hash.
- Each row names who made the change in `changed_by`: `STAFF` with the staff member, a reason code and a reason, `MEMBER` for the member itself through the customer site, or `SYSTEM` with a fixed reason code for a request from inside the network that names no person or a change JayPay makes on its own. A check on each table refuses a row that does not fit its kind.
- A change by staff reads `reasonCode`, `reason` and an optional `reference` from the body and the staff member from `X-JayPay-Staff`, and is refused as in 0066, with 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` and 403 `STAFF_NOT_NAMED`. `PUT /memberships/{id}` and `PUT /memberships/merchants` require it from every caller but the member itself, who may not make itself corporate. The API key routes require it from every caller but the signed-in member. A bank account registered by a request from inside the network that names no person is recorded as `SYSTEM` with the reason code `INSIDE_THE_NETWORK`.
- `GET /memberships/{id}/changes`, `GET /banking/account/{membershipId}/changes` and `GET /merchants/{merchantId}/api-key-changes` list the history newest first, a page at a time, as `GET /merchants/{merchantId}/changes` does. They name the staff member only to staff.
- `docs/change-records.md` lists every route that changes data as recorded or exempt with the reason, and `scripts/test_change_records.py` fails when a route is missing from it or a recorded route is missing from the test that checks its row.
- The history of a bank account shows only the last four characters of an account number after `****`, and `****` alone for a number of four characters or fewer, to staff and to the member alike, as the owner decided on 2026-12-07.
- A `SYSTEM` row names in `service` the workload that made the change, as the owner asked on 2026-12-07. The HTTP client of `jaypay_common` sends the name each service gives to observability in `X-JayPay-Service` on every call, `scripts/smoke.sh`, `scripts/seed.py` and traffic-generator send their own, and both gateways remove the header from what they receive. A change a service makes on its own, such as `SIGN_UP_UNDONE`, names that service. A sign-up or a registration of a bank account from inside the network that names no service is refused with 403 `SERVICE_NOT_NAMED`, and a check on each table refuses a `SYSTEM` row without `service` and any other row with one. The histories answer `service`, also to the member, and the admin console shows such a row as `System (payment-service)`.
- The admin console asks for a reason with a change of a profile and shows the three histories of a member.

## What we gave up

- The change of a field before the migrations has no row. A history starts with the first change after them.
- The route check reads the source text of `web.rs`, so a route added another way is not seen, and it checks that a recorded route writes a row for one request, not on every branch.
- The name in `service` is what the caller says about itself, and nothing proves it. A caller that can reach a service inside the cluster can give another name. [0076](../0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) proves it on Kubernetes and records in `service_proof` whether it was proven.

## When to decide again

- When a change is made by a Kafka handler or a scheduler on a member, an API key or a bank account, it needs a row of its own.

## Links

- [#292](https://github.com/chrysaor/jaypay-rs/issues/292)
- [0066](0066-every-change-of-the-terms-of-a-merchant-is-recorded-with-its-reason.md)
- [0064](0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md)
