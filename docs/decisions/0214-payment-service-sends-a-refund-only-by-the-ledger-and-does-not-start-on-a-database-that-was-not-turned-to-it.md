# 0214. payment-service sends a refund only by the ledger and does not start on a database that was not turned to it

## Release

0.22.0 (unreleased)

## Status

proposed

## Context

[0177](archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) let the ledger decide whether a refund is before or after the payout, behind a switch that an environment turns once with 0.21.0, and says that the way in which payment-service chose the side leaves in 0.22.0. [#748](https://github.com/chrysaor/jaypay-rs/issues/748) removes it. A new database still started the old way, because migration `0047` writes `LEGACY`, and every environment had the switch off.

A refund that was sent the earlier way and got no answer cannot be sent by the ledger instead: 0177 calls that a different request about the same entry. Such a refund, and a database that was not turned, need the code that this release removes.

## Options

For a database that 0.21.0 did not turn:

1. This release turns it when no refund sent the earlier way is open, as 0.21.0 does with the switch.
2. A migration turns only a database that never sent a refund. payment-service does not start on any other, and names the release and the runbook that turn it.

For a running instance that meets such a state:

1. It sends every refund to the ledger, whatever the database says.
2. It sends a first attempt only while the database says that the ledger decides, and repeats only what was sent that way.

For an open refund that was sent the earlier way in a database that says `LEDGER`:

1. payment-service does not start beside it.
2. payment-service starts, names it and holds back only that refund.

For the variable `PAYMENT_REFUND_LINE_BY_LEDGER` that an operator still sets:

1. payment-service refuses to start with it.
2. payment-service does not read it.

## Decision

Option 2 of each. The first and the second follow [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md) and [0213](0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md), which the owner confirmed for the payouts.

- **Birth.** Payment migration `0049` locks the row of `refund_line_authority`, which 0.21.0 reads under a shared lock before a first attempt, and in a later statement sets `LEDGER` when no refund has an attempt, an entry of the ledger or the state `NO_WALLET_TO_RECEIVE`. The last two find refunds that were sent before attempts were counted.
- **Start.** After its migrations, and before it adopts a payout control, takes a request or starts a worker, payment-service ends with an error when the mode is still `LEGACY`, logged as `REFUND_LINE_NOT_TURNED`. That is its only refusal for refunds. It names up to 20 open refunds that were sent the earlier way and changes no row but those its migrations change. The way out is 0.21.0 with `PAYMENT_REFUND_LINE_BY_LEDGER=true`, by [its runbook](https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md).
- **An open refund of before in a turned database.** A refund that is `REQUESTED` or `NO_WALLET_TO_RECEIVE` and has an attempt that was not sent as `LEDGER` does not keep payment-service from starting. Its id is logged once at each start at `ERROR` as `REFUND_SENT_BEFORE_THE_TURN`, up to 20 of them. One refund would otherwise stop every payment and payout, and 0.21.0 is no way out of it once the ledger decided a refund, because money-service then answers it 503 `REFUNDS_DECIDED_BY_THE_LEDGER`. An operator follows [the runbook](../runbooks/refund-controls.md#a-refund-that-was-sent-before-the-ledger-decided-its-side).
- **Its payment.** A quote that such a refund counts on is not dropped when the ledger decides another refund of the payment as one before the payout, as in 0.21.0, so `after_payout` of the refund does not change after it was sent. The ledger then refuses the payout of that quote and the payment is held with `LEDGER_REFUSED`. This condition leaves in 0.23.0 with `refund_line_authority`.
- **While it runs.** The first attempt of a refund reads the mode in the transaction that counts it, and is not made while the mode is `LEGACY`. The read takes no lock, because nothing sets `LEDGER` back to `LEGACY`, and one that still sees `LEGACY` only leaves the refund to the next sweep. A refund that was sent the earlier way is not sent. Both stay `REQUESTED` and are logged at `ERROR`. A sweep that picks one still adds to `sweep_attempts` and sets `last_tried_at`, and nothing else of the row changes. Staff who ask again are answered 409 `REFUND_NOT_WAITING`, because nothing would be sent. No defect is marked, because the sweep of 0.21.0 leaves a marked refund alone. A refund that was sent as `LEDGER` is repeated as `LEDGER`, whatever the mode says.
- **What stays.** `refund.line_mode` and `refund.asked_after_payout` are written as before: they are the history of a refund, and 0.21.0 chooses the route by them. `jaypay_refund_lines_asked_otherwise` and `RefundLineAskedOtherwise` stay. `POST /ledger/refunds` of money-service stays until a later change of #748, because 0.21.0 may still need it to conclude a refund.
- **The variable** is not read. A rollout and a rollback keep whatever is set, and 0.21.0 follows the row and not the variable once the row is `LEDGER`.

With option 1 for a database that was not turned, the code of the turn lives for one more release, and 0177 asks that payment-service is down for it. With option 1 for a running instance, the first refund sent to the ledger closes `POST /ledger/refunds` for good, and an open refund that 0.21.0 sent there would never end. Refusing the variable would stop an environment that did what 0177 asked.

## What we gave up

- A local stack or a kind cluster that refunded before this release does not start until 0.21.0 turned it, or it is made again.
- A refund that was sent the earlier way and that money-service answers 503 `REFUNDS_DECIDED_BY_THE_LEDGER` is ended by no release. Its payment, or every payout of its merchant when it is after the payout, waits until a person settled it, and there is no route for that unless it is `NO_WALLET_TO_RECEIVE`, which staff close. See [limitations](../limitations.md#payment-service).
- The turn of 0.21.0 also waits for payments that count a refund sent the earlier way after a payout the ledger did not answer. This release does not look for them in a database that says `LEDGER`, because the turn did not happen while one existed.
- No binary of 0.21.0 was run on the row that the migration leaves. Tests run the statements of 0.21.0 on it.

## When to decide again

In 0.23.0, when `refund_line_authority` goes and the check with it, and the condition that keeps the quote of a refund sent the earlier way.

## Links

- [#748](https://github.com/chrysaor/jaypay-rs/issues/748), [#730](https://github.com/chrysaor/jaypay-rs/issues/730)
- [0177](archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md), [0211](0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md), [0213](0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md)
