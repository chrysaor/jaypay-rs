# 0092. A payment stores the order id of its merchant, and an order is paid once

## Release

0.15.0

## Status

accepted. [0236](../0.22.0/0236-payment-service-names-the-order-of-a-payment-in-its-insert-and-the-trigger-stays-one-more-release.md) replaces what it says of who sets the column: from 0.22.0 the code of payment-service names it in its insert, and the trigger goes in 0.23.0. The rule and the one payment of an order are as it says.

## Context

#290 comes from the review of 2026-12-06 that read the service from the side of each party. The owner decided that day that every merchant must be able to check that its sales and its payouts are right, and that nothing may be missing without the system noticing. The issue found two gaps: the order id of the merchant was on `checkout_session` only, and the answer of a checkout session showed `PAID` for a payment that is paid and for one that is paid out. It asks for a column that is added, for a merchant that finds a payment by it, and for a field that is added to the session, so that the SDK of #201 keeps working.

The owner set the rest for this step. The service is held to the level of a real payment service. A merchant finds and reconciles a payment by its own order number, and that number shows the same wherever it is stored or read: the payment, the lists and the statement the merchant reads, the body of a webhook, and a refund. What happens when the same merchant pays the same order number twice is decided against what the industry does, with the reasons written here. A payment stored before this release has no order number, and that case gets a name too.

Since the issue was written, #328 changed the sessions: the same `orderId` with another amount, name or return URL is refused with 409 `ORDER_ID_REUSED`, and an expired session is answered as `EXPIRED`. The list of the payments of a merchant already showed and filtered `orderId` by reading `checkout_session` at each read, from #281.

## Options

For the same order number of the same merchant sent again, the owner named three: refuse it, allow a second payment, or treat it as the same request.

What three payment services document, read on 2026-12-07:

- Toss Payments asks for an `orderId` that is unique for each order, 6 to 64 letters, digits, `-`, `_` or `=`, and answers `DUPLICATED_ORDER_ID` for an order id that was already approved or cancelled, telling the merchant to go on with another order id. [API reference](https://docs.tosspayments.com/reference), [error codes](https://docs.tosspayments.com/reference/error-codes).
- PayPal requires the `invoice_id` of an order to be unique within a merchant account by default, and has `custom_id` to reconcile the transactions of the merchant with its own. [Create order](https://developer.paypal.com/docs/api/orders/v2/orders-create).
- Stripe gives a Checkout Session a `status`, `open`, `complete` or `expired`, and a `payment_status` beside it, and a `client_reference_id` to reconcile the session with the systems of the merchant. [The Checkout Session object](https://docs.stripe.com/api/checkout/sessions/object).

So Toss Payments and PayPal hold an order number to one payment by default, and Stripe leaves the reference to the merchant.

## Decision

The agent that built #290 chose the following within what the owner set.

- `payment.order_id` holds the `orderId` of the checkout session the payment took, by the rule the list of #281 read it with: the session whose id is the request id, of the same merchant and the same amount. Every place that shows the order reads this column: the list of a merchant and its filter, a refund, a line of the statement and `data.payment` of a webhook event. A refund, a statement line and an event store no copy.
- An order number of a merchant has at most one payment. The same order sent again is the same request and answers the first session with its payment. The same order number with another amount, name or return URL is refused with 409 `ORDER_ID_REUSED`, as #328 set it. A second payment under the order number does not exist: the unique index `payment_of_order` on the merchant and the order refuses it in the database, on top of the one session for an order and the one payment for a session. Two merchants may use the same order number.
- A trigger sets the column when a payment is inserted, and not the code of payment-service, so that the release before, which runs on this schema after a failed release, stores the order too. The migration gives the payments stored before it the order of their session by the same rule.
- A payment without an order is one of `POST /payment/request`, which has no session. Its `orderId` is null in every answer, and the merchant console names it `No order id`. After the migration no payment of a session is without its order, so null means only that.
- The answer of a checkout session adds `paymentStatus`, the status of its payment, and keeps `status` with its four values. `SETTLED` there tells a payment that is paid out from one that is paid.
- The answers with a payment that the Java version 0.9.0 gave stay as they are, without `orderId`, because the tests hold them equal to that version field for field.

## What we gave up

- An order whose payment failed, or whose session expired, cannot be tried again under the same order number. The merchant opens a session under another one, as decision [0044](../0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md) and #328 left it, so one order of the shop can have two order numbers here. Toss Payments refuses only an order number that was approved or cancelled.
- `POST /payment/request` takes no order number, so a merchant paid that way finds the payment only by its payment id or its request id.
- The rule that gives a payment its order is in a trigger and not in the code of the service.
- The order number of a merchant has the form of #201, 1 to 64 letters, digits, `-` or `_`, and no merchant sets whether a second payment of an order is allowed, as PayPal lets an account do.
- The consoles of staff neither show nor search the order number, and the member who paid does not see it.

## When to decide again

- When a merchant needs to try a failed or expired order again under the same order number.
- When a payment without a checkout session needs an order number.
- When staff need to find a payment by the order number of a merchant.

## Links

- [#290](https://github.com/chrysaor/jaypay-rs/issues/290)
- [#328](https://github.com/chrysaor/jaypay-rs/issues/328)
- [#281](https://github.com/chrysaor/jaypay-rs/issues/281)
- [#201](https://github.com/chrysaor/jaypay-rs/issues/201)
- [0044](../0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md)
- [0064](../0.14.0/0064-a-merchant-reads-its-own-payments-and-payouts-with-its-api-key-or-as-the-signed-in-member.md)
