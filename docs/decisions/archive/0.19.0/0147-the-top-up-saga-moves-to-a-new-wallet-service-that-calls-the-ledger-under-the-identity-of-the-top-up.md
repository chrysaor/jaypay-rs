# 0147. The top-up saga moves to a new wallet-service that calls the ledger under the identity of the top-up

## Release

0.19.0

## Status

accepted

## Context

Decision [0087](../0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) keeps the ledger in money-service and moves the top-up flow out. [#360](https://github.com/chrysaor/jaypay-rs/issues/360) is that step. Today the saga and the ledger meet in one transaction in two places: `MoneyService::recharge` claims the change and starts the saga in one commit, and the effects of the saga, run by outlast inside the transaction of the saga, write the wallet, the entry, the balances, the fact and the result of the command. The five other effects and the settlement of a review write the ledger the same way. Payments and remittances already store their intent, call the ledger over HTTP under one identity and send the same command again when the answer is lost.

A report of 2026-12-12 compared the options against the code and against what Airbnb, Uber, Toss Bank, Square, Stripe and Modern Treasury published about separating a flow from its ledger and moving work between systems. The owner approved its recommendation on 2026-12-12. The public sources describe running the old and the new system side by side, comparing them for the whole move and moving the work in flight last; none describes a tool that moves every running flow at once.

## Options

- Where the flow lives: a new `wallet-service` with its own database; inside remittance-service; a module of money-service called over HTTP.
- What the ledger offers: the existing credit command; commands for a top-up under one identity; a state machine of the top-up in the ledger.
- How the flow learns the result: the answer and the inquiry; the answer, the inquiry and the fact through an inbox.
- How the flows in flight change owner: all moved in a maintenance window; drained by the old workers only; new top-ups to the new service at once, the old ones drained, and the few left after the drain moved.
- When money-service is renamed ledger-service: first; as the last separate step; never.

## Decision

- A new `wallet-service` owns the top-up saga, its deadlines, its messages, its calls to banking-service and membership-service, the reviews, the late work and the notice `jaypay.wallet.recharged`. Its database is a new database on the same PostgreSQL instance or Aurora cluster.
- The ledger offers four commands under the identity of the top-up. Credit puts the money the bank sent in the wallet. Void ends a top-up that moved nothing, as the saga does today before it gives up the charge, so that a late credit is refused. Hold keeps money the bank moved that is not credited in `RECHARGE_SUSPENSE`, and release takes it out from there for a refund. Of credit and void the first to commit is the result and the later one answers it; hold may follow a void, because the money moved, and a held top-up is credited or released. The ledger never calls the bank. The report named three commands; the code showed that the saga records a top-up that moved nothing before it gives up, so void is the fourth.
- The saga takes the answer, the inquiry by the identity and the fact of the entry from an inbox of `jaypay.ledger.entries` to the same transition. It is the first consumer of the facts, and [#453](https://github.com/chrysaor/jaypay-rs/issues/453) checks it.
- At the handover, new top-ups go to wallet-service at once, money-service finishes the top-ups it started, and the ones left after the drain, such as those in review, are moved under their ids with their attempts. The balances, the journal and the open items are compared before, after and every hour in between.
- The routes callers use stay and the gateway sends them to wallet-service. Old top-ups are copied once so that the list of top-ups answers from one place. The ledger keeps every result under its request id, decision [0118](../0.17.0/0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md).
- money-service is renamed ledger-service as the last step of #360. The database keeps its name.
- The steps, each releasable on its own: the commands of the ledger, used by the saga in the same process first; the frame of wallet-service; the saga moved; the inbox and the check of #453; the handover; the old saga code removed, and its tables one release later; the rename.

## What we gave up

- One more workload, with its database, limits, policies, metrics and alerts.
- For one release both services run top-ups, each its own, and money-service keeps the saga code.
- Three ways to learn one result, each with its tests.
- Until the rename, the name money-service does not say what the service is.

## When to decide again

When a top-up by card or another method needs a flow that wallet-service cannot hold, or when the drain leaves more top-ups than a person can move by hand.

## Links

- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- [#453](https://github.com/chrysaor/jaypay-rs/issues/453)
- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
- Decisions [0087](../0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md), [0118](../0.17.0/0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md), [0119](../0.17.0/0119-a-credit-that-is-not-known-alerts-after-five-minutes-and-is-reviewed-by-a-person-after-thirty-and-the-inquiry-goes-on.md), [0143](0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md)
