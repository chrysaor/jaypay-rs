# 0168. The gateway sends the top-up routes to wallet-service, and money-service starts no new top-up

## Release

0.20.0

## Status

accepted

## Context

Decision [0147](../0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md) names the handover as the fifth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572): new top-ups go to wallet-service at once, money-service finishes the top-ups it started, the routes callers use stay and the gateway sends them to wallet-service, and old top-ups are copied so that the list of top-ups answers from one place. It leaves open how each of these is done. The code showed four things it does not name:

- The route customers use, `POST /money/increase-eda`, sends no bank account. money-service read the registered account from banking-service before the saga. The route of wallet-service, `POST /wallet/top-ups`, takes the account in its body.
- A customer repeats a top-up under its `requestId`. A repeat of a top-up money-service started arrives at wallet-service after the handover, which does not know it and would charge the bank again. The same holds for a `requestId` money-service used for another change: the ledger refuses the credit of wallet-service with `TOP_UP_OPENED_ELSEWHERE` after the bank was charged.
- A top-up money-service still runs changes its status after it was copied, and so does one that waits for a person, whose saga has ended, when a review settles it.
- The workloads of a release roll out in no fixed order. A money-service that refuses new top-ups before the gateway sends them to wallet-service refuses every top-up in between.
- A route of the gateway goes to the service of its prefix, `/api/money/` to money-service, and the service token the gateway adds names that service.

The handover is split over two pull requests. This record is about the first: the routes, the stop of new top-ups in money-service and the list. The move of the top-ups left after the drain and the comparison of the balances, the journal and the open items are the second.

## Options

- How money-service stops starting top-ups: remove its route; refuse a new `requestId` by a switch and keep answering the ones it knows.
- When it stops: in the release that moves the routes of the gateway; in a rollout after it.
- Where the registered account is read: the gateway or the site sends it; wallet-service reads it before it starts the saga; a new first step of the saga reads it.
- How a repeat of an old top-up is recognised: wait with the handover until every old top-up is copied; ask money-service about a `requestId` wallet-service does not know, until the copy is finished; ask it for as long as money-service holds the changes.
- How the list answers from one place: wallet-service asks money-service on every request and merges; one copy at the handover; copies in rounds until no top-up of money-service can change any more, with a read of the member at each request until then.
- How the gateway sends a route under `/api/money/` to wallet-service: a new prefix that the sites call; a route that names the service it moved to and keeps its path.

## Decision

- The gateway sends `POST /money/increase-eda` and `GET /money/top-ups/{membershipId}` to wallet-service, on the customer site and on the admin console. A route of `deploy/charts/gateway/values.yaml` names the prefix of the service it moved to in `moved`, keeps its path under `/api/money/`, and gets the service token of the service it goes to. The chart refuses to render when the path of a route that stays cannot be told from one that moved, because it would get the token of the wrong service. The sites change nothing.
- wallet-service answers both routes in the shape money-service gave them. Before it starts the saga it reads the registered account from `GET /banking/account/{membershipId}`. A member without one gets a top-up that fails with the reason money-service gave, through a void on the ledger, so that a late credit of the `requestId` is refused. While banking-service does not answer, nothing starts and the request is answered 503.
- The handover takes two rollouts. In the release that moves the routes, money-service still starts a top-up that reaches it, so that no order of the rollout refuses one. In a rollout after it, once the gateway of the environment sends the top-ups to wallet-service, an operator sets `MONEY_TOP_UPS_CLOSED` to `true`: a `requestId` money-service does not know is then refused with 409 `TOP_UPS_MOVED` before anything is recorded, a `requestId` it knows is answered as before, and its workers finish the top-ups it started. Its code and its route stay until the sixth step.
- money-service lists the top-ups it started, without the ones wallet-service opened on the ledger, on `GET /money/old-top-ups`, for wallet-service alone, all of them or those of one member, with whether the saga of each still runs, whether a review holds it, and whether money-service still starts top-ups. Asked about one `requestId`, it also says whether it used the id for any change the ledger would refuse a top-up of wallet-service for.
- wallet-service keeps one row for each top-up it lists in `top_up`. Its worker copies the old top-ups in rounds, every 5 minutes. The copy is finished after the first round in which money-service starts no top-up, runs the saga of none, and holds none in a review. A round does not finish the copy when an instance saw money-service start top-ups after the round began. It opens again when money-service says that it starts top-ups again, as after going back, which the worker asks every 5 minutes. A copy never changes a top-up wallet-service started.
- Until the copy is finished, the first page of the list of a member reads the top-ups money-service started for that member before it answers, so that it is whole before the first round and shows a review as it was settled. While money-service does not answer, it answers the top-ups wallet-service holds, so that a member whose top-ups all started at wallet-service is answered while money-service of the release before runs.
- wallet-service asks money-service about a `requestId` it does not know before it starts a top-up, on both of its routes and also after the copy is finished. One money-service started is kept and answered with its status, and no saga starts for it. One money-service used for another change is refused with 409 `REQUEST_ID_REUSED`. While money-service does not answer, nothing starts and the request is answered 503. A repeat of a copied top-up that is not ended asks money-service again.
- A read that is late cannot leave an older status in a finished copy: a copy never replaces `SUCCEEDED`, which money-service never changes, and a round, a list or a question about a `requestId` that reads a top-up money-service still runs or holds in a review opens the copy again in the transaction that keeps what it read, so the next round copies how it ended and a read that is dropped half way keeps nothing. money-service keeps no time or count of the changes of a top-up to compare, and `FAILED` is both the status before a refund is held and the one after it is released, so the statuses alone give no order.
- A top-up saga without a row of `top_up` gets its row from the worker of the copy, every 5 minutes, and from a repeat of its request, because the migration fills `top_up` once and an instance of the release before, which runs during the rollout, starts sagas without the row after it. The third step opened the route of wallet-service only in Compose and the local cluster, so dev and prod most likely hold no such saga.
- Every environment sets `WALLET_TOP_UPS_OPEN` and `LEDGER_TOP_UPS_OPEN` to `true`, because the routes of the gateway are the same in every environment.

## What we gave up

- A new top-up needs money-service to answer one more request, until the sixth step. The steps of its saga need the ledger of money-service anyway.
- Until the copy is finished, which waits for the reviews of money-service, every list of a member reads all the old top-ups of that member from money-service.
- An operator has a second rollout to do in each environment, and money-service starts a top-up a caller inside the network sends it until then.
- A new top-up needs banking-service to answer about the registered account before it is taken. money-service had the same dependency.
- The gateway chart has a second way to choose the service of a route, with a table of path prefixes in the Lua filter that adds the service token.
- The switch of money-service is not a way to run both at once: without `MONEY_TOP_UPS_CLOSED` and with the gateway on wallet-service, only a caller inside the network reaches the route of money-service.
- While the gateway changes, the same new `requestId` can reach money-service and wallet-service at once, between the question of wallet-service and the start of its saga. Each service then runs its own saga. Both charge the bank under the same id, which the bank takes once, and the ledger credits the `requestId` once: the step of wallet-service is refused and its top-up stays `LEDGER_REFUSED` for a person, see [limitations.md](../../../limitations.md#wallet-service).
- A `requestId` of a top-up through wallet-service is at most 48 characters, and money-service took 64, because the bank takes an id of at most 64 characters for the charge and for its refund, which wallet-service builds from the `requestId` with a prefix and a suffix.
- A review a person settles in money-service reaches the list when the member lists, the request is repeated or the next round runs, not at once. Moving the reviews is left to the second pull request.

## When to decide again

When the sixth step removes the saga of money-service: `MONEY_TOP_UPS_CLOSED`, `GET /money/old-top-ups`, the worker of the copy and `moved` in the gateway chart go with it or stay only as long as a route needs them.

## Links

- [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- Decision [0147](../0.19.0/0147-the-top-up-saga-moves-to-a-new-wallet-service-that-calls-the-ledger-under-the-identity-of-the-top-up.md)
- [Runbook of the top-ups of wallet-service](../../../runbooks/wallet-top-ups.md)
