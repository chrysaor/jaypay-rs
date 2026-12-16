# 0170. money-service retires its old top-ups once under a record, and wallet-service certifies its copy against it

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0169](0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md) lets the sixth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572) remove the saga of money-service once money-service has nothing left to do. The drain of `GET /money/old-top-ups` says that at one moment, but nothing kept it: a staff action could start legacy work again after it, a database could be restored from before it, and nothing told the release that removes the saga that wallet-service had copied the old top-ups against the same moment.

A plan of the third pull request of #572 was read by a review from outside the repository, which the owner asked for. It approved the plan on conditions and three decisions, D1 to D3, which the owner took as the review recommended. The conditions: the notices money-service sent again are a set bound by its digest, recomputed under the lock, and what proves each was applied is an attestation of the operator with its own digest; only an applied notice, or one closed as already counted with the receipt that corroborates it, counts; the drain is read on the connection that holds the lock; every staff path that starts legacy work is fenced on the same row; wallet-service certifies only a copy that every page of one walk ties to the same retirement, with no difference of an old top-up, and the two lists of old top-ups may differ only by a direct credit the ledger proves; the release checks run in two modes, before the retirement and before the removal.

## Options

- D1, where the retirement lives: a flag of the environment; one row in the database of money-service that nothing changes.
- D2, which notices need evidence one by one: every notice ever sent; the finite set that money-service set aside and sent again, with the reader of money-query-service shown to have passed the offsets taken after the drain.
- D3, how the evidence of money-query-service is read: money-service calls money-query-service; a read-only endpoint of money-query-service and a script of the operator, with no call between the two services.
- How wallet-service ties its copy to the retirement: a flag it sets itself; the `retirementId` that every page of `GET /money/old-top-ups` carries, written with the comparison and only if the copy did not change.

## Decision

- The retirement is one row of `top_up_retirement` in the database `money`, written once by `POST /money/top-up-retirement`, which only an admin reaches through the gateway. It takes the lock of `top_up_admission` first, then reads the drain and the set of notices on the same connection, and refuses while top-ups are admitted, while work is left, or when the notices are not the count and digest the operator checked. A refusal is kept in `review_action`. Every request after it answers the same `retirementId`. The code only inserts the row.
- Every staff action that starts legacy work, the resolution of a review, an ask of the bank, the actions on late work, the opening of an approval of them and the carrying out of an approved one, reads `top_up_admission` `FOR SHARE` and then the retirement in its own transaction, and answers 409 `TOP_UPS_RETIRED` after it. An ask whose bank answers after the retirement keeps the answer and settles nothing.
- `GET /money/top-up-retirement` reads the record and the drain from one snapshot and says `safeNow` only when both hold. The gauges `jaypay_legacy_top_ups_retired` and `jaypay_legacy_top_up_work` show the same.
- The notices that need evidence one by one are the ones money-service set aside and sent again. `GET /money/query/messages/{messageId}` of money-query-service says what it holds of each, and `scripts/release/top_up_retirement.py notices` passes only when each is applied, or closed as already counted with its receipt. Unknown, waiting, closed otherwise and parked fail. The operator checks that the reader passed the offsets taken after the drain, and the script that no recharge credited before the admission closed still waits or is parked. money-service does not call money-query-service.
- wallet-service certifies its copy in the comparison of the handover, in the transaction that keeps the comparison and only when the revision of the copy did not change, when every page of one walk names the same `retirementId` with a drained drain, no difference is of an old top-up, and every old top-up missing from `GET /ledger/legacy-top-ups` is `OTHER_CHANGE` at `GET /ledger/request-ids/{requestId}`. After it no round of the copy writes to it.
- `scripts/release/top_up_retirement.py before-post` checks the images, the rollout and the drain before the retirement, and `before-removal` checks that both services name the same retirement before the saga is removed.

## What we gave up

- A notice sent again more than 30 days before the check reads as unknown, because money-query-service deletes its receipt, and is checked by hand.
- The retirement does not reconcile every past record of money-query-service.
- After the retirement, no release before 0.20.0 may run, and no staff action settles a top-up of money-service whose work appears again: a person and an issue do.
- A copy that changes during a comparison is certified only by a later comparison.

## When to decide again

When work of the old top-ups appears after a retirement, or when the removal of the saga needs evidence the record does not hold.

## Links

- [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- Decision [0168](0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md)
- Decision [0169](0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md)
- [Runbook of the top-ups of wallet-service](../runbooks/wallet-top-ups.md#retiring-the-old-top-ups)
