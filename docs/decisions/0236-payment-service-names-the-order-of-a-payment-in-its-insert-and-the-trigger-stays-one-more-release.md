# 0236. payment-service names the order of a payment in its insert, and the trigger stays one more release

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

Decision [0092](archive/0.15.0/0092-a-payment-stores-the-order-id-of-its-merchant-and-an-order-is-paid-once.md) let the trigger `payment_takes_the_order_of_its_session`, payment migration `0038`, set `payment.order_id` when a payment is inserted, and not the code of payment-service, so that the release before stored the order too. It named that under what it gave up: the rule that gives a payment its order is in a trigger and not in the code of the service.

The owner holds that logic belongs in the code of a service and that the database has no trigger, and approved on 2026-12-25, with [#831](https://github.com/chrysaor/jaypay-rs/issues/831), that the code of payment-service writes the column itself. payment-service 0.21.0 does not name the column in its `INSERT` and relies on the trigger.

## Options

1. Keep the trigger as the only writer.
2. Read the checkout session in the application, give the new payment its order there, and insert it with the value.
3. Read the checkout session inside the `INSERT` that stores the payment.

For the trigger itself: remove it in this release, or keep it until payment-service 0.21.0 no longer runs on the schema.

## Decision

The owner chose that the code writes the column and that the trigger and its function are removed in 0.23.0, not now. The agent that built it chose option 3 over option 2.

- The `INSERT` of a payment in payment-service names `order_id` and reads it in the same statement: the `order_id` of the checkout session whose `session_id` is the `request_id`, of the same merchant and the same amount, and null when there is none. That is the rule of 0092, unchanged.
- Option 2 was not taken. `POST /payment/request` with the id of a session, its merchant and its amount takes the order too, so the rule needs a read of `checkout_session` for every payment and not only for an approval, which already holds the session. A read in a statement of its own before the `INSERT` sees the sessions of an earlier moment than the `INSERT`, and the trigger, which still runs, would overwrite a value that differs. In one statement the value is read when the row is written, as the trigger reads it, and `ON CONFLICT DO NOTHING` meets the unique index `payment_of_order` exactly as before.
- The trigger stays and runs before the row is stored, so while it exists it sets the same column again by the same rule. A session is never changed or removed by the service and its id is made by the service and told only once it is stored, so the two reads find the same session. The trigger reads a moment later than the statement began, and where that ever differed the value of the trigger is the one stored, as in 0.21.0.
- A rollback to payment-service 0.21.0 needs nothing: its `INSERT` without the column is filled by the trigger, which a test holds.
- What two payments under one order of a merchant answer is unchanged, with and without the trigger, which a test compares on a database whose trigger is dropped.

## What we gave up

- The rule is in SQL of the persistence adapter and not in the domain, so no unit test without a database reads it. The tests of `order_ids.rs` hold each of its three conditions.
- Until 0.23.0 the rule is written twice, in the statement and in the trigger, and the trigger still runs on every insert.
- A payment whose session was removed by hand and opened again under the same order still answers 500, because the unique index refuses its row and no payment has its request id. The service removes no session, and this record did not change the answer.

## When to decide again

When 0.23.0 removes the trigger and its function, which is the forward migration this record leaves open. When a payment needs an order that does not come from a checkout session, as 0092 names it.

## Links

- [#831](https://github.com/chrysaor/jaypay-rs/issues/831), [#290](https://github.com/chrysaor/jaypay-rs/issues/290)
- [0092](archive/0.15.0/0092-a-payment-stores-the-order-id-of-its-merchant-and-an-order-is-paid-once.md)
