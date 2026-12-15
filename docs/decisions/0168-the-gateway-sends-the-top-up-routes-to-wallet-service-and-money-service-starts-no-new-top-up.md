# 0168. The gateway sends the top-up routes to wallet-service, and money-service starts no new top-up

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0147](0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md) names the handover as the fifth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572): new top-ups go to wallet-service at once, money-service finishes the top-ups it started, the routes callers use stay and the gateway sends them to wallet-service, and old top-ups are copied so that the list of top-ups answers from one place. It leaves open how each of these is done. The code showed four things it does not name:

- The route customers use, `POST /money/increase-eda`, sends no bank account. money-service read the registered account from banking-service before the saga. The route of wallet-service, `POST /wallet/top-ups`, takes the account in its body.
- A customer repeats a top-up under its `requestId`. A repeat of a top-up money-service started arrives at wallet-service after the handover, which does not know it and would charge the bank again.
- A top-up money-service still runs changes its status after it was copied.
- A route of the gateway goes to the service of its prefix, `/api/money/` to money-service, and the service token the gateway adds names that service.

The handover is split over two pull requests. This record is about the first: the routes, the stop of new top-ups in money-service and the list. The move of the top-ups left after the drain and the comparison of the balances, the journal and the open items are the second.

## Options

- How money-service stops starting top-ups: remove its route; refuse a new `requestId` by a switch and keep answering the ones it knows.
- Where the registered account is read: the gateway or the site sends it; wallet-service reads it before it starts the saga; a new first step of the saga reads it.
- How a repeat of an old top-up is recognised: wait with the handover until every old top-up is copied; ask money-service about a `requestId` wallet-service does not know, until the copy is finished.
- How the list answers from one place: wallet-service asks money-service on every request and merges; one copy at the handover; copies in rounds until money-service runs no top-up, then no more.
- How the gateway sends a route under `/api/money/` to wallet-service: a new prefix that the sites call; a route that names the service it moved to and keeps its path.

## Decision

- The gateway sends `POST /money/increase-eda` and `GET /money/top-ups/{membershipId}` to wallet-service, on the customer site and on the admin console. A route of `deploy/charts/gateway/values.yaml` names the prefix of the service it moved to in `moved`, keeps its path under `/api/money/`, and gets the service token of the service it goes to. The chart refuses to render when the path of a route that stays cannot be told from one that moved, because it would get the token of the wrong service. The sites change nothing.
- wallet-service answers both routes in the shape money-service gave them. Before it starts the saga it reads the registered account from `GET /banking/account/{membershipId}`. A member without one gets a top-up that fails with the reason money-service gave, through a void on the ledger, so that a late credit of the `requestId` is refused. While banking-service does not answer, nothing starts and the request is answered 503.
- money-service starts a new top-up only where `MONEY_TOP_UPS_OPEN` is `true`, which no environment sets. Without it a `requestId` it does not know is refused with 409 `TOP_UPS_MOVED` before anything is recorded, a `requestId` it knows is answered as before, and its workers finish the top-ups it started. Its code and its route stay until the sixth step.
- money-service lists the top-ups it started, without the ones wallet-service opened on the ledger, on `GET /money/old-top-ups`, for wallet-service alone, with whether the saga of each still runs and whether money-service still starts top-ups.
- wallet-service keeps one row for each top-up it lists in `top_up`. Its worker copies the old top-ups in rounds, every 5 minutes, and stops for good after the first round in which money-service neither starts top-ups nor runs the saga of one. A copy never changes a top-up wallet-service started.
- Until the copy is finished, wallet-service asks money-service about a `requestId` it does not know before it starts a top-up. One money-service started is kept and answered with its status, and no saga starts for it. While money-service does not answer, nothing starts and the request is answered 503.
- Every environment sets `WALLET_TOP_UPS_OPEN` and `LEDGER_TOP_UPS_OPEN` to `true`, because the routes of the gateway are the same in every environment.

## What we gave up

- Until the copy is finished, a new top-up needs money-service to answer one more request. After it, wallet-service asks money-service only for the steps on the ledger.
- A new top-up needs banking-service to answer about the registered account before it is taken. money-service had the same dependency.
- The gateway chart has a second way to choose the service of a route, with a table of path prefixes in the Lua filter that adds the service token.
- The switch of money-service is not a way to run both at once: with `MONEY_TOP_UPS_OPEN` `true` and the gateway on wallet-service, only a caller inside the network reaches the route of money-service.
- At the moment the gateway changes, the same new `requestId` can reach money-service and wallet-service at once. Each service then runs its own saga. Both charge the bank under the same id, which the bank takes once, and the ledger credits the `requestId` once: the step of wallet-service is refused and its top-up stays `LEDGER_REFUSED` for a person, see [limitations.md](../limitations.md#wallet-service).
- A `requestId` of a top-up through wallet-service is at most 48 characters, and money-service took 64, because the bank takes an id of at most 64 characters for the charge and for its refund, which wallet-service builds from the `requestId` with a prefix and a suffix.
- A review a person settles in money-service is listed with the status of the last copy. Telling wallet-service the result is left to the second pull request.

## When to decide again

When the sixth step removes the saga of money-service: `MONEY_TOP_UPS_OPEN`, `GET /money/old-top-ups`, the worker of the copy and `moved` in the gateway chart go with it or stay only as long as a route needs them.

## Links

- [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- Decision [0147](0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md)
- [Runbook of the top-ups of wallet-service](../runbooks/wallet-top-ups.md)
