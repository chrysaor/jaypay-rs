# 0049. An operator settles a recharge that needs review, with a reason and an audit row

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

Decision [0048](0048-a-recharge-with-an-unconfirmed-rollback-is-asked-again-and-held-in-suspense.md) leaves a recharge whose refund the bank never confirmed in a state a person reviews, with its amount in `RECHARGE_SUSPENSE`. Nothing let a person finish it except a change in the database, which leaves no record. [#208](https://github.com/chrysaor/jaypay-rs/issues/208) asked for a list, two actions, and an audit row written with each action. It left open which role may act and whether resolving needs a second person as [#34](https://github.com/chrysaor/jaypay-rs/issues/34) does. 0048 left open which entry closes the suspense account for a charge that was not refunded.

## Options

Who acts:

- `admin` only.
- `operator` and `admin`, as for a member and a merchant.

A second person:

- Every resolution needs the approval of a second person now.
- One person and a reason now, and the approval comes with #34.

A charge the bank kept:

- Leave the amount in suspense and pay the member back outside the system.
- Give the member the money in the wallet: the recharge succeeds late.

## Decision

Proposed on the issue on 2026-12-06 and taken as the work started, the owner can change it before the merge.

- `operator` and `admin` act, `viewer` reads the list. The staff member is the `X-JayPay-Staff` header the gateway fills. An action without that header or without a reason is refused.
- "Ask again" sends the rollback to banking-service once more. A confirmed refund settles the recharge as `REFUNDED`, any other answer stays in the list with that answer as its last error.
- "Resolve" takes the outcome the operator found. `REFUNDED` records the reverse of the suspense entry and stores the wallet change as `FAILED`. `CHARGED` records the same reverse entry and then the entry of a recharge that succeeded, debit `BANK`, credit the wallet, raises the balance, stores the wallet change as `SUCCEEDED` and tells `jaypay.wallet.recharged`.
- Every action writes a row to `review_action` with the action, its outcome, the reason and the staff member, in the transaction of the change.
- One person resolves. The second person comes with #34.

## What we gave up

- Until #34, one operator can close a recharge held in suspense alone, in either direction. The audit row names that person and the alert `RechargeNeedsReview` says such a recharge exists.
- `CHARGED` trusts what the operator read at the bank. Nothing in the system checks it.
- The list holds recharges only. Remittances and payments whose sweep gave up are the next part of #208.

## When to decide again

- With #34: whether a resolution goes through the approval of a second person.
- When a real bank is connected: whether `CHARGED` can be checked against a statement.

## Links

- [#208](https://github.com/chrysaor/jaypay-rs/issues/208)
- [#34](https://github.com/chrysaor/jaypay-rs/issues/34)
- [0048](0048-a-recharge-with-an-unconfirmed-rollback-is-asked-again-and-held-in-suspense.md)
