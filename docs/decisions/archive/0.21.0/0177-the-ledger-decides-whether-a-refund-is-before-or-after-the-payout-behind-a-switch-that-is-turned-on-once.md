# 0177. The ledger decides whether a refund is before or after the payout, behind a switch that is turned on once

## Release

0.21.0

## Status

accepted

## Context

A refund of a payment is recorded before or after the payout of that payment: before it, the payables of the merchant go down, and after it the merchant owes its share. Until 0.21.0 payment-service chose the side, from its own rows, and money-service recorded the refund on the side it was asked. The two services keep their rows in two databases, so a refund and a payout of one payment asked at once could end on two sides: payment-service counting on a payout the ledger did not hold, or the other way round. [#730](https://github.com/chrysaor/jaypay-rs/issues/730) asks that a refund and a payout of one payment asked at once agree in both databases.

The design of #730 lets money-service decide, under the lock of the debit that every payout and refund of a payment takes. The review of the rollout of 2026-12-18 looked at how that reaches an environment that still holds refunds sent the old way and instances of two releases, and found that a flag read by each instance at each request is not enough:

- Two instances with different values, or one instance before and after a restart, send one refund with two contracts.
- A money-service of the release before ignores a field it does not know and records the refund on the side it was asked, while payment-service takes the answer as a decision of the ledger.
- A refund sent the old way whose answer was lost keeps no trace of how it was sent, and a repeat under the new contract is a different request about the same entry.
- A generic 409 or an answer without the side, read as a refusal, gives the amount of a refund back to the payment although the ledger may hold it.

The owner asked that the review be followed, that the change be split from the generation of the quote, decision [0176](0176-a-payout-is-asked-by-the-generation-of-its-quote.md), and chose how the switch is turned on: payment-service is taken down for a moment, without a separate feature that stops new refunds.

## Options

For how money-service is asked to decide:

- **A. A field in the body of `POST /ledger/refunds`.** A money-service of the release before ignores it. The review refused it.
- **B. Another route, `POST /ledger/refund-decisions`.** A money-service of the release before answers 404, which is no answer. The review asked for a contract an earlier server cannot run.

For where the mode of a refund lives:

- **A. The environment variable of each instance, read at each request.** The review refused it for the reasons above.
- **B. The row of the refund, written before the first request, and one row of the environment that is turned once.** The review recommended it.

For how the switch is turned on:

- **A. A rolling restart with the variable set.** Instances of both values run at once.
- **B. payment-service down, a check, then every instance up with the variable set.** The owner chose it.

For when the old way is removed:

- **A. In 0.21.0.** No release would then run beside a ledger that records as asked.
- **B. In 0.22.0.** The owner chose it: 0.21.0 ships with the switch off.

## Decision

**B, B, B and B: money-service decides on a route of its own, each refund keeps the mode it was first sent with, the environment turns to the ledger once, with payment-service down, and the old way leaves in 0.22.0.**

- `POST /ledger/refund-decisions` records a refund on the side the ledger decides and answers it as `afterPayout`. `POST /ledger/refunds` keeps the contract of 0.20.0: the side the caller asks, 409 `PAYOUT_RECORDED`, no `afterPayout` in the answer.
- Once money-service took a request on the route of the ledger, whether it recorded that refund or refused it, `refund_line_authority.by_ledger_since` is set and `POST /ledger/refunds` answers 503 `REFUNDS_DECIDED_BY_THE_LEDGER` before it writes anything. An instance of an earlier release that comes back cannot add a refund on the side it chose.
- `refund.line_mode` and `refund.asked_after_payout` keep how a refund was sent. payment-service writes them in the transaction that counts the first attempt, under the lock of the payment and then of the refund, and commits before the request. Every later attempt sends what the row keeps, whatever the instance was started with. What was asked is never changed, and `refund.after_payout` is what the refund counts as.
- A refund with an attempt and no mode was sent by an earlier release, so it is `LEGACY`.
- `refund_line_authority` of payment-service keeps the mode of the environment, `LEGACY` at first. An instance started with `PAYMENT_REFUND_LINE_BY_LEDGER=true` turns it to `LEDGER`, in one transaction that first checks that no refund sent as `LEGACY` is open and that no payment counts such a refund after a payout the ledger did not answer as recorded. When one is, the instance logs them, counts them in `jaypay_refund_line_activation_waits` and goes on as `LEGACY`.
- The row is not turned back. An instance started without the variable in an environment that is `LEDGER` sends by the ledger and logs a warning.
- A refund sent as `LEDGER` is concluded only by an answer that names the payment, the refund, the entry, the amount, the fee and a boolean `afterPayout`. Any other 2xx, and a 400 or 409 whose code does not say that nothing was recorded, marks the refund with `ledger_defect_at`, neither refuses it nor gives its amount back, and is not sent again by itself. A 404 and a 503 are no answer.
- A refund asked as after the payout that the ledger decides as before it drops the quote of the payout by the rule of decision 0176, for that refund: the next run pays what is left. When the payout is proved, by a transfer, an attempt, an answer of the ledger or a concluded refund after it, the quote is kept and the payment held with `LEDGER_REFUSED`. A refund asked as before that the ledger decides as after holds the payment the same way.
- **After an environment is `LEDGER`, no binary of 0.20.x of payment-service or money-service is run in it.** A payment-service of 0.20.x does not read `refund.line_mode` and would send a `LEDGER` refund with the side it chose. money-service refuses that with 503, and nothing puts the refund right but a 0.21.0 instance. A recovery goes forward: fix and deploy a later build.
- [#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes the variable, the `LEGACY` mode, `POST /ledger/refunds` and the reading of an answer without `afterPayout` in 0.22.0, once every environment is `LEDGER`.

## What we gave up

- payment-service is down for the minutes of the activation. Payments, refunds and settlement runs are refused meanwhile.
- 0.21.0 ships with both ways of sending a refund and the tests of both.
- An environment that is `LEDGER` cannot be taken back to `LEGACY`, and a restore of a database from before the activation needs the runbook.
- The answer of a refund the ledger does not prove stays a defect for a person.

## When to decide again

- An environment cannot take payment-service down. The activation then needs a way to stop new refunds while instances run.
- 0.22.0 removes the old way, #748.

## Links

- [#730](https://github.com/chrysaor/jaypay-rs/issues/730), [#748](https://github.com/chrysaor/jaypay-rs/issues/748)
- [Runbook](https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md)
- [0072](../0.15.0/0072-a-refund-after-the-payout-is-owed-by-the-merchant-and-kept-back-from-its-next-payouts.md), [0176](0176-a-payout-is-asked-by-the-generation-of-its-quote.md)
