# 0051. A payment the sweep gave up on is only tried again by hand

## Release

0.14.0

## Status

accepted

## Context

The sweep of payment-service stops after its attempts and leaves the payment `REQUESTED`: money-service never said whether the payer was debited. [#208](https://github.com/chrysaor/jaypay-rs/issues/208) asked for a list and for actions with an audit row, and decision [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) set what a record of an action by hand holds.

## Options

- Try again only.
- Try again, and close the payment as failed by hand.
- Try again, and refund the payer by hand.

## Decision

- A person tries the payment again. The debit goes out with the request id it always had, `payment-<paymentId>-decrease`, so it debits once, and the payment ends `PAID` or `FAILED` by the answer of money-service.
- Nothing closes or refunds such a payment by hand. In its one stuck state nobody knows whether the payer was debited: closing it as failed could keep money of a payer who was debited, and a refund could give back money that was never taken. 0050 refuses the refund of a remittance in the same state for the same reason.
- The try carries a reason code, a reason and an optional reference, and its row in `review_action` is written before the debit is sent. A trigger refuses updates and deletes of the table.
- `operator` and `admin` act. A retry moves no money in a new direction, so it needs no second person.

## What we gave up

- A payment stuck while money-service stays down has no way out of the list.

## When to decide again

- When money-service can be asked whether a debit happened without sending it: closing by hand on that answer.

## Links

- [#208](https://github.com/chrysaor/jaypay-rs/issues/208)
- [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md)
