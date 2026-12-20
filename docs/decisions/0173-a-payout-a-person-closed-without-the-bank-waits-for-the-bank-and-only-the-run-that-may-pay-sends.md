# 0173. A payout a person closed without the bank waits for the bank, and only the run that may pay sends

## Release

0.21.0

## Status

accepted

## Context

Decision 0172, in [#727](https://github.com/chrysaor/jaypay-rs/issues/727), says that a new request key is issued only on evidence that the earlier attempt moved nothing and can never be carried out, that a close by a staff member is not that evidence, and that an inquiry never sends. [#728](https://github.com/chrysaor/jaypay-rs/issues/728) names the two places of payment-service in 0.20.0 that break it:

- `CLOSED_AS_NOT_PAID` let the next run send attempt n+1 under a new request id, also when banking-service closed the transfer without an answer of the bank, `CLOSED_WITHOUT_THE_BANK`. One transfer for each request id at the bank does not prevent two transfers under two ids, and 0.20.0 could only name the payment paid twice afterwards.
- The inquiry of a settlement run sent the stored attempt when banking-service held no row under its id, `NO_TRANSFER`, so an inquiry was a send. A run asked about open payouts only after it passed the payout stop and the reconciliations, so a payout sent before a stop stayed unconfirmed during it.

The money moves to money-service and banking-service in [#730](https://github.com/chrysaor/jaypay-rs/issues/730) and [#731](https://github.com/chrysaor/jaypay-rs/issues/731). This record is about what payment-service does until then.

## Options

For a payout closed without the bank:

- **A. No new attempt until the bank answered for the closed attempt.** The run keeps asking, `REFUSED`, `NEVER_RECEIVED` or `VOIDED` lets the next attempt go out, and a payment whose bank never answers stays `PAID` with a reason of its own.
- **B. A new attempt after a wait.** A time is not evidence, and the retry model of #727 pays twice under it, the case `closed_retry`.
- **C. A new action of a person that sends the next attempt.** The word of a person is the close that 0.20.0 already took, under another name.

For an open attempt banking-service holds no row for:

- **D. Never send it again, and leave it to a person.** A stop of payment-service between the storing of an attempt and its transfer then leaves a payout no inquiry can ever answer, because the bank never saw it, and A gives the person no action either.
- **E. The run that may pay sends it under the same request id, and an inquiry only reports it.** banking-service sends one transfer for each request id, so a first request that is still on its way and the repeat make one transfer.
- **F. A new request id.** Absence of a row is not evidence that the first request cannot arrive, the case `absence_retry` of the model.

## Decision

A and E.

- A payout `CLOSED_AS_NOT_PAID` with `closed_without_the_bank` and no `bank_answered_after_close_at` is followed by no attempt. The insert of an attempt refuses it in its own statement, and the domain type of the last payout says so to the run. The payment waits with the reason `PAYOUT_CLOSED_WITHOUT_THE_BANK`. A close the bank answered, `BANK_VOIDED` or `BANK_SAID_NOT_PAID`, is followed by the next attempt as before.
- Each run first asks the bank about every open last attempt of a `PAID` payment of a merchant that is switched on, whatever stops the payouts, and settles what the bank paid. A merchant that is held, stopped or has a negative balance is followed too, as with `ask-again`, because the step records what the bank did and sends nothing. The answer belongs to the attempt it was asked about, and the paying part of the run asks again when the last attempt is another one by then, and always right before it sends. The inquiry returns the state and whether banking-service holds no transfer, and sends nothing. `ask-again` of a person is answered during a stop for the same reason.
- Only the part of the run that passed the stop and the reconciliations sends, and it sends an open attempt again only under its own request id and only when the inquiry of that run found no transfer.

The tests keep the two counterexamples of the model as orders of events that end with one transfer, and the property test of the orders of events now holds that a payout lands at most once for each payment, where it allowed two before.

## What we gave up

- A payment whose payout a person closed without the bank is not paid while the bank does not answer for the closed attempt, and nothing in the system moves it on. Before, the merchant was paid by the next run, at the risk of being paid twice.
- E trusts banking-service to send one transfer for each request id. The permission of money-service that is consumed once, P2 of decision 0172, replaces that trust in #731.
- The merchant console still shows `PAYOUT_NOT_SENT` as the `notPaidReason` of a payout closed as not paid, which comes from the state of the payout alone.

## When to decide again

- #731 gives banking-service the single permission to send: the send under the same request id after `NO_TRANSFER` goes through it or goes away.
- A bank cannot say for good that a closed transfer was not paid: how the merchant is paid another way is decided then, as decision 0172 says.

## Links

- [#728](https://github.com/chrysaor/jaypay-rs/issues/728), [#686](https://github.com/chrysaor/jaypay-rs/issues/686), [#727](https://github.com/chrysaor/jaypay-rs/issues/727)
- [Decision 0067](archive/0051-0100/0067-every-situation-of-a-payout-has-a-state-and-its-handling.md)
- [Settlement](../runbooks/settlement.md)
