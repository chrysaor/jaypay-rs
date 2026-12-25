# 0238. money-service loses the saga of its old top-ups and keeps two reads and the tables until 0.23.0

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

wallet-service runs every top-up since the handover of 0.20.0. money-service kept the code of the top-ups it had started before: the saga and its workers, the reviews, the late work, the retirement, and their gauges, alerts and pages. Removing that code is the sixth step of [#572](https://github.com/chrysaor/jaypay-rs/issues/572).

- Decision [0233](0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md) made money-service start only on a database whose old top-ups are retired and that holds no work of one. So nothing in 0.22.0 gives that code anything to do.
- wallet-service 0.21.0 calls `GET /money/old-top-ups` for each new top-up and `GET /ledger/legacy-top-ups` before it certifies its copy. It has to run beside money-service of this release in a rollout and after a rollback. wallet-service of this release still reads `GET /money/old-top-ups` when its database keeps no retirement and in the check of an owner.
- `jaypay_recharge_rollbacks_unconfirmed` counts every change of the ledger that is `ROLLBACK_UNCONFIRMED`, and a hold of wallet-service for a refund the bank did not confirm sets that status.

## Options

The issue names one way, to remove the code. What was open was when: in 0.22.0, or after the payout work of [#731](https://github.com/chrysaor/jaypay-rs/issues/731) and [#732](https://github.com/chrysaor/jaypay-rs/issues/732), which changes the same files of money-service.

## Decision

On 2026-12-25 the owner moved the sixth step of #572 to [#831](https://github.com/chrysaor/jaypay-rs/issues/831), to be done in 0.22.0, and decided the same day to start it without waiting for #731 and #732.

- money-service has no `POST /money/increase-eda`, no `GET /money/top-ups/{membershipId}`, and no route under `/money/reviews`, `/money/late-work` and `/money/top-up-retirement`. money-query-service has no `GET /money/query/messages/{messageId}`, which only the script of the retirement called. The two routes of the customer site go to wallet-service as before.
- The saga, its workers, the settings `MONEY_TOP_UPS_CLOSED` and `RECHARGE_DEADLINE_ATTEMPTS`, the alerts `RechargeNeedsReview`, `RechargeRefundEvidenceConflicts` and `WalletRechargedSetAside` with their gauges, the gauges `jaypay_legacy_top_ups_retired` and `jaypay_legacy_top_up_work`, and `scripts/release/top_up_retirement.py` are gone.
- `GET /money/old-top-ups`, `GET /ledger/legacy-top-ups`, the drain they and the start check read, the start check itself and every table stay until 0.23.0. No migration is added.
- `RechargeRollbackUnconfirmed` and `RechargeHeldInSuspense` stay, because they count the top-ups of wallet-service.
- The admin console loses the lists of the reviews and of the late work of money-service, and nothing replaces them. The Reviews page keeps the direct top-ups, the remittances, the payments and the pending accounts.

## What we gave up

- No page of the admin console lists the top-ups of wallet-service that wait for a person, or a late deadline or message. `GET /wallet/reviews` answers the first, and SQL the second, see the [runbook](../runbooks/wallet-top-ups.md).
- Old top-ups are retired with 0.21.0 only. 0.22.0 can neither settle nor retire one.
- Work of an old top-up that comes back is seen only when money-service starts, no longer by a gauge.
- Nothing deletes the ended sagas and the handled messages of the old top-ups any more, which `forget-ended-recharges` did after 30 days.
- The removal changes files of money-service that #731 and #732 change too.

## When to decide again

In 0.23.0, when wallet-service 0.21.0 no longer has to run beside money-service and the two reads and the tables can go.

## Links

- [#831](https://github.com/chrysaor/jaypay-rs/issues/831), [#572](https://github.com/chrysaor/jaypay-rs/issues/572)
- [0061](archive/0.14.0/0061-a-deadline-of-a-top-up-fails-after-ten-attempts-and-a-person-acts-on-late-work.md), [0168](archive/0.20.0/0168-the-gateway-sends-the-top-up-routes-to-wallet-service-and-money-service-starts-no-new-top-up.md), [0169](archive/0.20.0/0169-a-review-of-a-top-up-is-settled-by-what-the-bank-said-and-money-service-finishes-the-reviews-it-holds.md), [0170](archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md), [0234](0234-wallet-service-keeps-the-retirement-money-service-names-once-and-neither-copies-nor-compares-the-old-top-ups.md)
