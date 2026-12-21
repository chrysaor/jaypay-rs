# 0091. A payment in review is closed by voiding its debit first

## Release

0.15.0

## Status

accepted

## Context

A payment the sweep gave up on stays `REQUESTED` because money-service never said whether the payer was debited. Decision [0051](../0.14.0/0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) gave it one action, `retry`, which sends the debit again, and no closing, because nothing could ask whether the debit happened without sending it. A person who did not want the payer debited any more had no action. This is gap 5 of [flow-states.md](../../../flow-states.md) and [#265](https://github.com/chrysaor/jaypay-rs/issues/265). The issue asks for a way to learn whether the debit was applied, by its request id, that a debit arriving later cannot overtake, and names the void of a request id that [#256](https://github.com/chrysaor/jaypay-rs/issues/256) added to money-service for increases. The owner does not accept a closing without checking the fact that the service can check.

## Options

- A read of the debit by its request id. A debit that is still on its way arrives after the read and applies, so the read cannot close a payment. The issue rules this out.
- The void of the request id, as decision [0055](../0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) does for the credit of a remittance. The issue names it, and it was chosen.
- Let the sweep void the debit by itself after its last try. The issue asks for an action of a person, and a payer who repeats the request after the sweeps would find the payment failed. The agent that implemented the issue left the void to a person.
- Put the closing behind the approval by amount of decision [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md). That decision covers actions that move money without an answer of the bank. The closing moves no money and its result is the answer of the ledger, so the agent left it outside.

## Decision

- money-service adds `POST /money/decrease/void`, called by payment-service only. It claims the request id as `VOIDED` in `wallet_change` when no change holds it, like `POST /money/increase/void`, and answers `VOIDED`, `FAILED`, `APPLIED` or `NOT_SETTLED`. A decrease that arrives under a voided id answers status 4 and moves no money.
- payment-service adds `POST /payment/reviews/{paymentId}/close` for a payment in the review list. It needs the staff member, a reason code and a reason, and takes a reference, as `retry` does.
- The action writes a `CLOSE` row of `review_action` with the outcome `STARTED` before it asks money-service, then voids `payment-<paymentId>-decrease`.
- `VOIDED` and `FAILED` end the payment `FAILED`. `APPLIED` finishes it `PAID`, so it is paid out like any other. The second `CLOSE` row has the outcome `DEBIT_VOIDED`, `DEBIT_FAILED` or `DEBIT_APPLIED` and is written in the transaction that changes the payment. `DEBIT_VOIDED` keeps the request id in `voided_request_id`, payment migration `0036`.
- `NOT_SETTLED` and no answer write the outcome `VOID_NOT_CONFIRMED`, answer 503 `VOID_NOT_CONFIRMED` and leave the payment in review.
- payment-service reads status 4 of a debit as failed, so a payment whose debit was voided and whose close did not finish ends `FAILED` on the next try or sweep.

## What we gave up

- While money-service is down the payment still cannot leave the list. The closing needs its answer.
- The reference stays optional, as decision 0051 set it for `retry`. The answer of the ledger is the evidence of the closing.
- One person closes at any amount.
- A person who closes a payment whose debit was applied gets a paid payment, which is not what the word says. The answer and the admin console name the debit as `APPLIED`.

## When to decide again

- When a payment in review should be closed while money-service is down.
- When the sweep should void the debit by itself.

## Links

- [#265](https://github.com/chrysaor/jaypay-rs/issues/265)
- Decisions [0051](../0.14.0/0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md), [0055](../0.14.0/0055-a-refund-by-hand-voids-the-credit-or-the-transfer-first.md) and [0077](0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md)
