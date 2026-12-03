# 0028. The staff makes a member corporate

## Release

0.12.0 (unreleased)

## Status

accepted

## Context

`POST /api/membership/memberships` is open on the customer site, without a token, and took `corp: true`. Anyone registered as a corporate member, which payment-service accepts as a merchant. The source check before 0.11.0 found it, and [#125](https://github.com/chrysaor/jaypay-rs/issues/125) asks who makes a member corporate.

## Options

- The staff, in the admin console.
- A sign-up of its own for merchants.

## Decision

The owner picked the staff.

- A sign-up that comes through the customer site with `corp: true` answers 403 `CORPORATE_BY_STAFF` and stores nothing. A sign-up without the flag creates a personal member.
- An operator or an admin makes a member corporate with the edit of the admin console, `PUT /memberships/{membershipId}`, which existed.
- The sign-up page of the customer site has no "Corporate account" box.
- `make seed`, `make smoke` and `make e2e` sign a merchant up as a personal member and make it corporate with the operator account, `STAFF_OPERATOR_USERNAME` and `STAFF_OPERATOR_PASSWORD` of `infra/docker/.env`.
- A sign-up that does not come through the customer site still takes the flag, like every request on a service port, which only workloads inside the network reach.

## What we gave up

- A merchant cannot start alone. It waits for the staff before it takes its first payment.
- `scripts/seed.py` needs a staff account next to the password of its customers, on every stack it seeds.

## When to decide again

When merchants sign up in numbers the staff cannot handle, or when the partner site gets a sign-up.

## Links

- Issue [#125](https://github.com/chrysaor/jaypay-rs/issues/125)
- Issue [#113](https://github.com/chrysaor/jaypay-rs/issues/113), whose source check found it
