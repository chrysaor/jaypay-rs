# 0139. banking-service has no registration of a bank account that skips the checks

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

banking-service had two registrations of a bank account. `POST /banking/account/register` asks membership-service about the member and the bank about the account before it stores anything. `POST /banking/account/register-eda` stored the account without asking either.

The gateway did not route the second one, so only a caller inside the cluster reached it. Its one caller was the smoke test, which used it to give a bank account to a member that membership-service does not know, and so to bring a top-up to the member check of the saga.

A payout of settlement goes to the bank account on file of a merchant.

[#543](https://github.com/chrysaor/jaypay-rs/issues/543) names the question.

## Options

1. Keep the endpoint for callers inside the cluster, as it was.
2. Remove the endpoint. The smoke test loses the scene that needed it.

## Decision

Option 2. The owner chose it on 2026-12-12: a registration that skips the checks is attacked the day it is exposed.

- The route and the function behind it are gone. A `POST` to the old path answers 405, because the path now reads as `GET /banking/account/{membershipId}`, and registers nothing.
- The smoke test registers its accounts through `POST /banking/account/register`.

## What we gave up

- The smoke test no longer brings a top-up to a failed member check on a running stack. A member that membership-service does not know cannot have a bank account, so its top-up is refused at the request, and the smoke test checks that. The failed member check stays tested in money-service against a stand-in for membership-service.

## When to decide again

- When a member can stop being valid after it registered a bank account: the smoke test can then reach the member check without a registration that skips it.

## Links

- [#543](https://github.com/chrysaor/jaypay-rs/issues/543)
