# 0279. A member becomes valid by a notice of a confirmed bank account and by no edit

## Release

0.23.0

## Status

accepted

## Context

A member is to move money only after registering a bank account that the bank confirmed, [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095). Every service that moves money already asks membership-service whether a member is valid, so the valid flag is the one place where that rule can hold for all of them.

Nothing could set the flag. A sign-up stored `true`, and an edit had to send `valid: true`, answered 400 `MEMBERSHIP_MUST_STAY_VALID` otherwise and kept the stored value whatever it was. The admin console showed a checkbox for it that changed nothing.

banking-service is the service that knows of a confirmed account, since [0276](0276-the-bank-confirms-an-account-where-it-is-registered-and-each-refusal-has-its-own-code.md).

## Options

- membership-service asks banking-service about the accounts of a member each time another service asks whether the member is valid.
- banking-service publishes an event of a registered account and membership-service consumes it.
- banking-service tells membership-service over HTTP, on a route that only it may call, and may tell it again.
- Staff set the flag by an edit.

## Decision

`PUT /memberships/{membershipId}/confirmed-bank-account` tells membership-service that the bank confirmed an account of the member. It takes no body. One transaction locks the row of the member, sets `is_valid` when it is not set and writes one `VALID` row of `membership_change` by `SYSTEM` with the reason code `BANK_ACCOUNT_CONFIRMED`, the calling service and how its name was known. A member that is valid already gets the same answer and no row, so the caller may send the notice any number of times and needs no key for it. A member that is not stored answers 404 `MEMBERSHIP_NOT_FOUND`.

Only banking-service may call the route. It is in `backend/libs/common/callers.json` with that one caller, and the handler refuses every other service, a staff member and the customer site with 403 `CONFIRMED_BANK_ACCOUNT_NOT_FOR_THIS_CALLER`, and a request that names no service with 403 `SERVICE_NOT_NAMED`. Both gateways remove `X-JayPay-Service`, so the route cannot be used from outside.

An edit of a member has no `valid`. The request field and `MEMBERSHIP_MUST_STAY_VALID` are gone, and a `valid` that a console of 0.22.0 still sends is ignored whatever it holds. The admin console shows the state of the member and no input for it.

A sign-up still stores a valid member in this change. Making it store one that is not valid, and what banking-service sends, come in the later changes of [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095).

## What we gave up

membership-service does not check the notice against banking-service. It trusts the caller that the allow-list names, proven by its service token where the cluster requires one and only declared on Compose.

Nothing makes a member not valid on this route. A member whose only account is removed stays valid, and the one-time alignment of members without an account is its own change.

A request to edit a member with `valid: false` answered 400 and now answers 200 with the stored value. No screen sent it.

## When to decide again

When a member can lose the last confirmed account, or when another fact than a bank account decides whether a member may move money. Then the flag needs a way down, with its own reason code.

## Links

- [#1095](https://github.com/chrysaor/jaypay-rs/issues/1095)
- [`PUT /memberships/{membershipId}/confirmed-bank-account`](../../../api-contract.md#put-membershipsmembershipidconfirmed-bank-account)
- [How membership-service does it](../../../flow-states.md#how-membership-service-does-it)
- [Change records](../../../change-records.md)
