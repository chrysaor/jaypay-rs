# 0140. A hold sets money of a wallet aside and names where its capture goes

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

A payment takes the money from the wallet at once. A flow whose outcome is known later, such as a card authorization that is captured afterwards, has no way to set money aside without moving it. [#358](https://github.com/chrysaor/jaypay-rs/issues/358) asks for a hold that is created, captured, released and expired, each as a command of the ledger, with what remains of a hold checked under the same lock as the balance.

`wallet.reserved` and `account_balance.reserved` exist since 0.18.0 and no code wrote them.

Two instances of two releases run side by side during a rollout. An instance of 0.18.0 debits a wallet down to zero and does not read `reserved`.

The issue leaves five questions open, and a report put the options of each before the owner.

## Options

A. Where a capture credits the amount.

1. The caller says it when it opens the hold, and the hold keeps it.
2. The caller says it when it captures.

B. Which accounts can be held.

1. The wallet of a member only.
2. The wallet of a member and what a merchant is owed.

C. What ends a hold that nobody captured or released.

1. A worker that runs on a schedule, takes due holds with `FOR UPDATE SKIP LOCKED` and ends them.
2. A deadline for each hold.
3. No worker: a hold past its time is ignored when the available amount is read.

D. Who reaches the endpoints.

1. Services inside the cluster only, named one by one. The gateway does not route them.
2. Staff, through the gateway.

E. How the release reaches a stack where the previous release still runs.

1. 0.19.0 holds the code, and no hold is opened until a switch is turned on after every instance runs 0.19.0.
2. Two releases: one that reads `reserved`, and a later one that opens holds.

## Decision

A1, B2, C1, D1 and E1. The owner chose the options the report recommended on 2026-12-12.

- `ledger_hold` keeps a hold with its key, its account, the authorized, the captured and the released amount, its counter lines, its state `OPEN`, `CAPTURED`, `RELEASED` or `EXPIRED`, when it expires, and who opened and who ended it, when and why. The table keeps the captured and the released amount together at or below the authorized amount, and a hold open exactly while something remains.
- The code of the service opens and ends a hold. No function or trigger of the database does.
- A hold is written first and the balance row second, in one transaction, by every command of a hold. Opening a hold raises `wallet.reserved` only where `balance - reserved` covers the amount, in one statement.
- A debit of a wallet takes only `balance - reserved`.
- The counter lines are checked when the hold is opened: together with the debit of the wallet they are an entry the ledger would record.
- `POST /ledger/holds`, `POST /ledger/holds/{holdKey}/release` and `GET /ledger/holds/{holdKey}` are not routed by the gateway. The two that write need `X-JayPay-Service`, and only payment-service is let through.
- `LEDGER_HOLDS_OPEN` is the switch of E1. Not set, the service opens no hold and answers 409 `HOLDS_NOT_OPEN`. A release of a hold answers either way.
- The work comes in steps. The first holds a wallet and releases a hold. What a merchant is owed, the capture, the worker of the expiry and the reconciliation follow under the same issue.

## What we gave up

- A capture cannot credit another account than the hold named. A flow that learns the merchant after it holds the money needs a release and a new hold.
- The switch is one more thing an operator turns, and a stack where it stays off opens no hold.
- A hold of a part and a capture of a part are not open. The issue leaves them to the design of the card payment, [#237](https://github.com/chrysaor/jaypay-rs/issues/237).

## When to decide again

- When a flow needs to capture to an account it did not know when it held the money.
- When the card payment of #237 needs a capture of a part.
