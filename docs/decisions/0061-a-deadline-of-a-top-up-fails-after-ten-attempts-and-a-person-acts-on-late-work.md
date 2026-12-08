# 0061. A deadline of a top-up fails after 10 attempts, and a person runs it again or cancels a call

## Release

0.14.0

## Status

accepted

## Context

money-service gave its deadline worker `max_attempts: u32::MAX`, so a deadline of a top-up never became failed. `docs/flow-states.md` and `docs/message-guarantees.md` described a failed deadline, one that used its attempts and never runs again, as a state of a top-up, with the alert `DeadlineFailed`. [#272](https://github.com/chrysaor/jaypay-rs/issues/272) asked which of the two was meant. [#262](https://github.com/chrysaor/jaypay-rs/issues/262), gap 1 of `docs/flow-states.md`, asked for a list of the failed deadlines and of the outbox messages that wait, for an action that runs a failed deadline again, and that a top-up whose deadline failed ends or reaches the review list.

What the decisions and the source say:

- Decision [0012](archive/0001-0050/0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md), released with 0.10.0, says that a deadline that fails runs again after 1 second, doubling up to 30 seconds, without a limit, and that no sweep is left. The setting came with the commit of that decision.
- The handler of a deadline writes only through the transaction it receives, which rolls back with every run that fails, so a run that is repeated changes nothing twice.
- `durably_deadline::overdue` measured the time since `due_at`, and each retry moves `due_at` into the future. A deadline that failed every 30 seconds was therefore never due for 5 minutes, and `DeadlineOverdue` did not fire for it. Only a `WARN` for each attempt showed it.
- The calls of a top-up share one key in `durably_outbox`, the request id, so a call that cannot be sent holds back every later call of its top-up, the rollback at the bank included.
- A first version of this record kept the setting of 0012 and added the list without an action. It left a top-up whose deadline keeps failing as running until the cause is gone, with nothing a person can do. The owner then decided, on 2026-12-06: every situation gets a state of its own and a way to handle it, and no situation stays as unclear as "unconfirmed".

## Options

Whether a deadline of a top-up may fail:

- No limit, as 0012 set it. An alert and a list show a deadline that keeps failing, and no state says that the automatic recovery ended.
- A number of attempts. After them the deadline is marked failed, the top-up is in a state with a name, and a person runs the deadline again with a reason that is recorded, as decisions [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) and [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) do for a remittance and a payment.

How a top-up whose deadline failed reaches the review list:

- Write `wallet_change.review_needed_at` when the deadline fails. The worker marks the deadline failed in a statement of its own, outside any transaction of money-service, so a second writer would have to follow it, and the mark would have to be taken back when the deadline runs again.
- Read the failed deadlines in the query of the list. The row of `durably_deadline` with `failed_at` is the record, and the list cannot disagree with it.

## Decision

This record replaces the part of decision 0012 that says a deadline is retried without a limit.

- A deadline of a top-up is tried 10 times, 1 second apart at first, doubling up to 30 seconds, which takes about 2 and a half minutes. Then it is marked failed and does not run by itself. The number is the setting `RECHARGE_DEADLINE_ATTEMPTS` of money-service, 10 when it is not set, and Compose and the three environments under `deploy/envs` set 10.
- A failed deadline raises `DeadlineFailed`, is on the list of late work as `failed` whatever its age, and puts its top-up on `GET /money/reviews` with the state `DEADLINE_FAILED`, the id of the deadline, its attempts and its last error. The query of the review list reads the failed deadlines, and `review_needed_at` stays what it was: the mark of a refund the bank did not confirm, state `ROLLBACK_UNCONFIRMED`. `ask-again` and `resolve` answer `NOT_IN_REVIEW` for a top-up whose deadline failed, because they settle a refund.
- `POST /money/late-work/deadlines/{deadlineId}/run-again` makes a failed deadline due at once with all 10 attempts. It answers 409 `DEADLINE_NOT_FAILED` for a deadline that is not failed or does not exist, so a second call changes nothing, and 409 `DEADLINE_NAMES_NO_TOP_UP` for a deadline whose payload is no request id, which would fail the same way.
- `POST /money/late-work/messages/{messageId}/cancel` deletes a call of a top-up that waits in the outbox: `check-membership`, `check-registered-bank-account`, `request-firm-banking` or `rollback-firm-banking`. The later calls of the top-up go on, and the saga is not moved: its deadline ends the top-up as it does when no answer comes. In the checks it fails the top-up, in the charge it fails the top-up and sends the rollback to the bank, and in a rollback it sends the next rollback and at the end holds the amount for review. It refuses with 409, and changes nothing, in four cases:
  - `MESSAGE_IS_NO_CALL`: the message is `wallet-recharged`, a credited top-up on its way to Kafka. No deadline stands behind it, so nothing else would tell the other services.
  - `MESSAGE_BEING_SENT`: a sender holds the message right now. A charge that is in flight could reach the bank after the rollback that the cancellation frees.
  - `TOP_UP_HAS_NO_DEADLINE`: the saga of the message runs and has no deadline, so nothing would end the top-up.
  - `MESSAGE_NOT_WAITING`: no message has this id, which also answers a second call.
- Both actions follow the actions of a review: operator or admin at the gateway, the staff member in `X-JayPay-Staff`, `reasonCode`, `reason` and an optional `reference`, and a row of `review_action` in the transaction of the action, so an action whose record cannot be written does not happen. The new column `review_action.subject` names the deadline, or the message and its kind.
- `durably_deadline` keeps the time a deadline was first due in the new column `first_due_at`, and `overdue` counts from it, so `DeadlineOverdue` fires 5 minutes after that time for a deadline that is retried as for one that no worker ran. `durably_outbox` already does the same with `published_at`.
- `GET /money/late-work` lists the deadlines first due and the messages published more than a minute ago and every failed deadline, the oldest first and at most 100 of each, with the top-up, the kind, the attempts, the last error and the time since when. The Reviews page of the admin console shows both lists to every staff role and the two actions to an operator and an admin.
- `durably-deadline` gets `run_again` and `durably-outbox` gets `cancel`, the two calls the actions need.

## What we gave up

- A top-up whose deadline failed stays as it is until a person runs the deadline again, and a deadline whose cause is still there fails again after 10 more attempts. No action ends such a top-up without its deadline.
- A cancelled call may have reached the other service in an attempt that failed. Without a cancellation the rollback waits until banking-service answered the charge. After one it goes at once, so it covers a charge banking-service already recorded and not one that an earlier attempt still carries to it. The person who cancels a charge has to know from the bank side that no such attempt is on its way, and says so in the reason. Cancelling a rollback leaves the next rollback, or the review, to find out.
- A call that is cancelled while the deadline of its top-up is failed ends nothing by itself: the deadline has to be run again as well.
- A `wallet-recharged` message that Kafka never takes stays in the outbox and holds back the later ones of its member. A person sees it and cannot cancel it.
- `jaypay_recharges_needing_review` and `RechargeNeedsReview` still count only the refunds the bank did not confirm. `jaypay_deadlines_failed` and `DeadlineFailed` count the failed deadlines.
- The list shows the 100 oldest of each. `jaypay_outbox_messages` says how many messages there are, and nothing counts the late deadlines.
- An instance of the release before this one does not read `RECHARGE_DEADLINE_ATTEMPTS` and retries without a limit. While both run, a deadline is marked failed only when an instance of this release takes its tenth attempt or a later one.

## When to decide again

- When a deadline of a top-up is found that cannot succeed however often it runs: an action that ends the top-up by hand, and what it does with the charge.
- When a `wallet-recharged` message is found that can never be sent: what tells the other services instead.

## Links

- [#262](https://github.com/chrysaor/jaypay-rs/issues/262)
- [#272](https://github.com/chrysaor/jaypay-rs/issues/272)
- [0012](archive/0001-0050/0012-money-service-runs-the-top-up-saga-on-the-durably-crates.md)
- [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md)
- [0059](0059-a-worker-outlives-a-panic-and-counts-it.md)
