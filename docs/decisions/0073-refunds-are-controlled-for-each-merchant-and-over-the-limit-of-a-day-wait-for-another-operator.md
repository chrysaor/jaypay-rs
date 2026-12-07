# 0073. Refunds are controlled for each merchant, and those over the limit of a day wait for another operator

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

#295 is step 3 of the refunds of #146. It asks for a switch of the refunds of each merchant and a limit of amount and count per day, changed only by staff with a reason and the actor, for a refund over the limit to wait in `AWAITING_APPROVAL` until an operator approves or refuses it with a reason recorded in the transaction of the change, for an API key that names whether it may refund, and for a refund after 180 days or to a payer without a wallet to be handled by an operator with a reason and evidence. Decision [0072](0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md) left that evidence out.

The owner decided on 2026-12-07 that a person cannot approve what that person asked for, that the names of operators are not shown to the merchant, that the approval by bands of amount of #34 is not part of this step, so one approver of the operator role or above is enough as long as it is not the operator who asked, and that the record of an approval keeps the requester, the approver and the amount so that #34 can extend it. The record of a change takes the columns of #292: `changed_by`, `staff`, `service`, `reason_code`, `reason` and `reference`, kept by a trigger.

## Options

The owner named each choice, so only one way was built.

## Decision

- `merchant_refund_control` keeps `refunds_enabled`, `daily_amount_limit` and `daily_count_limit` of a merchant. A merchant without a row has refunds on and no limit. `PUT /merchants/{merchantId}/refund-controls` changes them for staff only and writes a row of `merchant_refund_control_change` with the values before and after and the reason, in the same transaction.
- A merchant whose refunds are off has each refund of its key refused as `REFUNDS_DISABLED`.
- A refund that would pass the limit of the last 24 hours of its merchant is taken as `AWAITING_APPROVAL` and holds the money and the payouts as a `REQUESTED` one does. `POST /settlement/refunds/{refundId}/approve` and `.../refuse` decide it, and `refund_approval` keeps the refund, the payment, the merchant, the amount, the requester, the decision and the staff member with the reason, in the transaction of the change. The operator who asked for the refund cannot approve it.
- `merchant_api_key.scopes` names `CHECKOUT`, `READ` and `REFUND`. A key issued before keeps all three, and a new key gets all three unless the request names fewer.
- An operator refunds after the window or past the refunds of a payment, and asks again about or closes a refund to a payer without a wallet, only with `reference`, which the refund or the row of `review_action` keeps.
- The merchant sees the refunds staff asked for without the name of the operator and without the reference.

## What we gave up

- One operator approves whatever the amount, until #34.
- The limit counts the refunds of the last 24 hours, not those of a calendar day, and counts the refunds staff ask for too.
- The controls of a merchant are changed through the API only, until the admin console of #35 shows them.

## When to decide again

- When #34 adds approval by bands of amount.
- When the change records of #292 reach this service, so that `merchant_refund_control_change` and `refund_approval` take its shared form.

## Links

- [#295](https://github.com/chrysaor/jaypay-rs/issues/295)
- [#146](https://github.com/chrysaor/jaypay-rs/issues/146)
- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
- [#292](https://github.com/chrysaor/jaypay-rs/issues/292)
- [0070](0070-a-paid-payment-is-refunded-in-full-or-in-part-until-its-payout-starts.md)
- [0072](0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md)
