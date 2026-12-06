# 0066. Every change of the terms of a merchant is recorded with its reason

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

The review of 2026-12-06, which read the service from the side of each party, found that `PUT /merchants/{merchantId}` overwrites the fee rate and the status of a merchant and that nothing keeps who changed them, when, why, or what they were before, while the fee rate decides how much money a merchant gets. The owner decided the same day that every merchant must be able to check that its sales and its payouts are right, and that nothing may be missing without the system noticing. [#287](https://github.com/chrysaor/jaypay-rs/issues/287) asks for a row in the transaction of each change with the value before and after, the staff member, the reason and the time, a row that cannot be changed or deleted, a change refused without the staff member or the reason, a history that staff and the merchant read, and a reason that the admin console asks for. The owner's rule for an action of a person is that it writes the reason code, the reason, a reference to the evidence and the staff member in the transaction of the change, and the rule for a table of records is that a trigger refuses its updates and deletes.

## Options

What is recorded, when it is recorded and who must name themselves were set by the issue and the owner's rules, so only one way was recorded for them.

For what the merchant reads, the instructions for this work named two ways: the history with the staff member, as staff reads it, or the history without the staff member and with the reason, the reason code, the reference and the time. They recommended the second.

## Decision

- The table `merchant_term_change` of the migration `0008` holds one row for each term that changed, `FEE_RATE` or `STATUS`, with the merchant, the value before, the value after, the reason code, the reason, an optional reference, the staff member and the time. A trigger refuses every update and delete, and a check refuses a row without a staff member unless the system wrote it.
- `PUT /merchants/{merchantId}` reads `reasonCode`, `reason` and `reference` and the staff member from `X-JayPay-Staff`, and refuses as the review actions do, with 400 `REVIEW_REASON_REQUIRED`, 400 `REVIEW_REASON_CODE_UNKNOWN` and 403 `STAFF_NOT_NAMED`. It writes the change and its rows in one transaction, so a change whose row cannot be written changes nothing, and a request that changes no value writes no row. It checks the fee rate and the status first, as the Java version did.
- The record that the first payment or checkout session of a merchant makes at the default fee rate writes its first rows in the same statement, with the reason code `ENROLLED`, the reason that the system enrolled it and no staff member. The migration writes the terms of every merchant that exists as its first rows with the reason code `HISTORY_STARTED`, so the history of each merchant starts with its value.
- `GET /merchants/{merchantId}/changes` lists the history newest first, a page at a time, and reads the request as the reads of 0064 do. It names the staff member only to a request of the admin console. The merchant reads every row with the reason code, the reason, the reference, the time and whether staff or the system made it, and `staff` is null.
- `GET /merchants/{merchantId}` adds `suspendedAt`, `suspensionReasonCode` and `suspensionReason` while the merchant is switched off, without the staff member.
- The admin console asks for the reason code, the reason and an optional reference with the terms, and lists the history under them.

## What we gave up

- The merchant does not read which staff member changed its terms, only that staff did.
- A merchant switched off before the migration answers the time of the migration as `suspendedAt` and the reason code `HISTORY_STARTED`, because nothing kept the real time and reason.
- A request that changes no value still needs a reason, and leaves no row.

## When to decide again

- When a merchant needs the name of the staff member to dispute a change, the answer to the merchant names it.

## Links

- [#287](https://github.com/chrysaor/jaypay-rs/issues/287)
- [0064](0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md)
- [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md)
