# 0176. A payout is asked by the generation of its quote

## Release

0.21.0

## Status

accepted

## Context

payment-service works out what a payout owes when its run starts the payout, and money-service records the payout entry in another database. Since [#749](https://github.com/chrysaor/jaypay-rs/pull/749) money-service answers 409 `PAYOUT_QUOTE_STALE` when a refund recorded before the payout lowered what the merchant is owed, and payment-service held the payment with `LEDGER_REFUSED` for a person.

The design of [#730](https://github.com/chrysaor/jaypay-rs/issues/730) proposed to drop what payment-service had worked out when no bank attempt exists. The review of 2026-12-18 refused that guard: "no bank attempt exists" is not enough, because a stale answer about one quote says nothing about a later quote of the same payment. It enumerated four orders of a refund, a new quote, its entry and the late answer, and two of them, `FRQAP` and `FRQPA`, erased the later quote under that guard.

The review of the rollout on the same day asked that these changes be tested and merged apart from the change of who decides the side of a refund, which waits behind a switch.

The owner asked that both reviews be followed.

## Options

For when a stale quote is dropped:

- **A. Drop it when no bank attempt exists.** The review refused it.
- **B. A generation kept with each quote, checked by every writer.** The review recommended it and said that it needs columns of payment-service.

For the fee of the payout entry:

- **A. The fee the payment keeps when the request is sent.** A refund taken between the quote and the request changes it, and the ledger answers a mismatch.
- **B. The fee kept with the quote.** The review asked for it.

## Decision

**B and B: payment-service keeps a generation and the fee with each quote of a payout, and takes an answer of the ledger only for the generation it was asked with.**

- `payment.payout_quote` is the generation, `payment.payout_fee` the fee of the quote, and `payment.payout_posted_at` the time the ledger answered that generation as recorded. The start of a payout raises the generation and clears the time. A hold is released on an answer of the ledger only when that answer is about the generation in force.
- A transfer is asked of the bank, and a payout that keeps back everything is finished, only for a quote the ledger answered as recorded.
- `PAYOUT_QUOTE_STALE` drops the quote when it is the current generation, the ledger did not answer it as recorded, no attempt exists and no refund of the payment counts on it as a refund after the payout. What the payout owes, what it keeps back, the fee and the time it started are cleared together, with the hold of that quote, the generation is raised so that no later quote takes the number of the dropped one, and the next run starts a new quote.
- `payment.payout_stale_owed` keeps the amount of the quote that was dropped. A quote of the same amount that the ledger answers as stale again is not dropped a second time.
- Otherwise the quote is kept and the payment held with `LEDGER_REFUSED` for a person.
- A refusal of the ledger holds a payment only while the quote it was asked with is still the quote of the payment.

## What we gave up

- A stale quote that a refund after the payout counts on is not put right by the service. A person settles the payment.
- A payment-service of the release before does not clear `payout_posted_at` when it starts a payout again. [#733](https://github.com/chrysaor/jaypay-rs/issues/733) keeps the writers of an earlier release out.
- The permission to send is still checked by payment-service before the bank. One send for one permission inside the ledger is [#731](https://github.com/chrysaor/jaypay-rs/issues/731).

## When to decide again

- #731 adds the permission of a send. The time the ledger answered a quote is then replaced by that permission.
- The second pull request of #730 lets money-service decide the side of a refund. A refund the ledger records before a payout that only started then drops the quote by the same rule.

## Links

- [#730](https://github.com/chrysaor/jaypay-rs/issues/730)
- [0172](0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md), [0174](0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md)
