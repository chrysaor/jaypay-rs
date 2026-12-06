# 0056. A top-up looks the registered account up before it opens its transaction

## Release

0.14.0 (unreleased)

## Status

accepted

## Context

`MoneyService::recharge`, behind `POST /money/increase-eda`, opened a database transaction, claimed the request id in `wallet_change` and then asked banking-service for the registered account of the member, which may take the request timeout of 10 seconds. The pool of an instance holds 3 connections, so three slow answers held every connection and every other request of the instance waited. [#210](https://github.com/chrysaor/jaypay-rs/issues/210) asked that the call moves out of the transaction or that the reason it must stay is recorded. `tests/connections.rs` reproduced it: with three lookups held, a read of a balance got no connection.

The transaction did three things around the call. Its `INSERT ... ON CONFLICT (request_id) DO NOTHING` into `wallet_change` let one of several copies of a request go on. A request id that was already stored answered with its row before banking-service was asked, so a repeat still answered after the member lost the account. And the row, the wallet, the saga and its first call were written together or not at all.

## Options

- Ask banking-service first and open the transaction after, with a read of `wallet_change` before the call.
- Commit the `PENDING` row first, call, and write the saga in a second transaction, as banking-service does for a transfer in decision [0053](0053-a-lease-on-the-row-lets-one-request-send-a-transfer.md).
- Leave the call in the transaction and record why.

## Decision

- The request reads `wallet_change` for its request id on a connection it gives back at once. A stored row answers the request, or refuses it as a reused id when it names another change, and banking-service is not asked.
- Otherwise the request asks banking-service while it holds no connection and no transaction.
- Then it opens the transaction and claims the request id with the same `INSERT ... ON CONFLICT (request_id) DO NOTHING` as before. The copy whose insert wrote the row fails the top-up when the member has no account, or opens the wallet and starts the saga, and commits. A copy whose insert found the row answers with that row and writes nothing. The claim, the saga and its first call are still one transaction, so a request id starts one saga.
- The first option was chosen over the second because the lookup is a `GET` that changes nothing at banking-service. A request that stops between the answer and the commit leaves no row and has moved no money, and the same request sent again starts from the beginning, as a request did that stopped inside the old transaction. Committing the row first would leave a `PENDING` wallet change without a saga when the request stops there, a state that nothing moves on, which decision 0053 accepts only because a transfer has to be on record before the bank is asked.
- The fail points `money-before-commit` and `money-after-commit` stay where they are, at the commit of the transaction.

## What we gave up

- Copies of a new request that arrive together each ask banking-service, where the second used to wait in the database for the first and then asked nobody.
- A first request costs one more query, the read before the call.
- The account is read before the request id is claimed, so the saga can start with an account that changed in between. The saga checks the account again in its own step.
- `POST /money/increase` and `POST /money/decrease`, and the routes built on them, still ask membership-service for the member inside the transaction of the change, in `MoneyService::change`. Three slow answers of membership-service hold the pool the same way. This record leaves it as it is.

## When to decide again

- When the lookup before a top-up changes something at banking-service, because then a stop after it has to leave a row.
- When the member check of a direct wallet change moves out of its transaction, which can read `wallet_change` first in the same way.

## Links

- [#210](https://github.com/chrysaor/jaypay-rs/issues/210)
- [#244](https://github.com/chrysaor/jaypay-rs/issues/244)
