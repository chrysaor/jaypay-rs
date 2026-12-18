# 0179. An adjustment request is one row, decided once, and its state is read from the ledger

## Release

0.21.0

## Status

accepted

## Context

Every adjustment of the ledger got a key of its own, so one sent again after its answer was lost was recorded a second time, [#718](https://github.com/chrysaor/jaypay-rs/issues/718). The first attempt, the branch `feature/714-adjustment-request-id`, put a caller's `requestId` into the keys of three places with three lifetimes: the book of actions taken alone, the approval and the entry of the ledger. Three local reviews found seven problems on that one axis. The issue asked for a design reviewed before the code, with the state of one request in one place, every change under one lock, the moment the book counts it, and how two releases of a rollout agree. A design was reviewed by the owner and an external review on 2026-12-18, and the owner approved its second version with its recommendations.

## Options

1. Keep the key in the three places and add checks between them, as the first attempt did.
2. One row for each request, written once in the transaction that decides it, with the state read from the row, its approval and its adjustment.

The owner chose 2. The review found three gaps in its first version, which the decision closes: an instance of the release before ignores a `requestId` and records under a key of its own, so a later release cannot recognise that request; a key of the new form could meet a key of before; and two unique references do not prove that a request and its approval belong together.

## Decision

- `POST /ledger/adjustment-requests` takes a `requestId`, a UUID, and an instance of the release before answers the path 404 and writes nothing. `POST /ledger/adjustments` keeps its contract until 0.22.0, and the service makes a `requestId` for each of its requests.
- `ledger_adjustment_request`, money migration `0055`, keeps one row for each request with its path, `ALONE` or `APPROVAL`, its approval, a digest of the body and the staff member. No status is stored and no code changes or deletes the row.
- One transaction decides a request: the lock of the `requestId`, then the lock of the staff member and the day, then, only for a request recorded at once, the payout control, then the ledger. A request that waits for approval does not take the control, so a payout that holds it does not keep the request from waiting. No other path takes the control before the lock of a staff member. The count toward the day, the row and the adjustment commit together, or the approval and the row do. A refusal writes nothing, and the same `requestId` may be sent again. An approval that ended without an adjustment spends the `requestId`.
- The control of the payouts is held while a request is recorded and advanced once, when an entry is posted. A request that only waits for approval neither holds nor advances it.
- The keys of a request have a namespace of their own, `adjustment:req:<requestId>` and `money:adjustment:req:<requestId>`. A key that is taken by a row the request does not own is never adopted.
- `ledger_adjustment` names its request and its path, and composite references bind the request to its approval and to its path, so an adjustment of one request under the approval of another is refused by the database.
- An adjustment that a carrier of the release before wrote for the approval of a request is recognised by the action, the subject, the amount, the incident and the staff member.
- A request whose facts do not agree answers 503 `ADJUSTMENT_REQUEST_INCONSISTENT`, posts nothing, is counted by `jaypay_adjustment_requests_inconsistent` and raises `AdjustmentRequestInconsistent`. Each refusal for it, also of a request that has no row because a key of its namespace is taken, counts in `jaypay_adjustment_requests_refused_as_inconsistent_total` and raises `AdjustmentRequestRefusedAsInconsistent`. It does not stop the payouts.
- The book of actions taken alone is read in the transaction of the request, so a failure of it fails the request instead of sending it to a second person. The other services keep that fallback.

## What we gave up

- The console keeps the lock and the warning of #715 until it sends a `requestId`, which [#718](https://github.com/chrysaor/jaypay-rs/issues/718) does in a second pull request. A request sent without one through `POST /ledger/adjustments` is not protected.
- The table is kept from change by the code, a test and the gauge, not by the database: the runtime role still owns its tables until the roles are separated.
- The gauge reads every request at each recount of the reconciliation runs.

## When to decide again

- When `POST /ledger/adjustments` is removed in 0.22.0.
- When the roles of the database are separated, and the table can be insert and select only.

## Links

- [#718](https://github.com/chrysaor/jaypay-rs/issues/718)
- [0077](archive/0051-0100/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md)
- [0174](0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md)
