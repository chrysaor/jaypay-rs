# 0058. A paid payment that is not paid out is listed with its reason, and a payout is only asked again

## Release

0.14.0

## Status

superseded by [0067](0067-every-situation-of-a-payout-has-a-state-and-its-handling.md)

## Context

A settlement run leaves a paid payment unpaid for several reasons, and before this only some of them left a row: a merchant without a registered bank account and a payout the ledger refused left a log line, and no alert and no page named the payments that waited. [docs/flow-states.md](../flow-states.md) listed this as gaps 6 and 7, and [#266](https://github.com/chrysaor/jaypay-rs/issues/266) asked for an alert, a list and actions. Decisions [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md) and [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md) set what a record of an action by hand holds and that no action closes a row whose money nobody can place.

## Options

For the reason a payment waits:

- Store every reason on the payment.
- Read the reasons that a row already holds, the status of the merchant and of the last payout, and store only the two that left no row.

For the actions on a payout:

- Ask the bank again under the same request id.
- Send the payout again under a new request id, to the same account after a refusal or instead of an unconfirmed one.
- Close a payout by hand as paid or as cancelled.

## Decision

- The reason is read where a row holds it. `payment.settlement_hold`, with `settlement_held_at`, stores only `NO_BANK_ACCOUNT` and `LEDGER_REFUSED`, which no other row says, and a run clears it once the ledger records the payout. A stored copy of the status of a merchant or of a payout could differ from the row it copies.
- Every paid payment is in `GET /settlement/unpaid-payments` with one reason, and one that no run got to has `NOT_TRIED`. The alert `PaidPaymentNotPaidOut` is on the age of the oldest payment of a reason and fires after an hour, the time `BankTransferNotConfirmed` waits, so a payment that the next run pays raises nothing.
- A person asks the bank again about an `UNCONFIRMED` payout. The transfer goes out under the request id the payout always had, which is what every run sends, so the bank pays it at most once.
- The ask is refused where a run would pay nothing: while a payout stop is in force, while the ledger does not reconcile or cannot be read, and for a merchant that is switched off. The same request pays when the bank never received the first one, so an ask can move money and holds to the conditions of a run.
- No action sends a payout under a new request id. The bank knows a transfer by its request id, so a second id is a second transfer, and it pays twice when the first one was paid after all.
- No action closes a payout by hand. Nothing in payment-service knows whether the bank paid an unconfirmed payout, as in 0051.
- The ask carries a reason code, a reason and an optional reference, and its row in `review_action`, with the new column `payout_id`, is written before the bank is asked. `operator` and `admin` act, as on a payment review.

## What we gave up

- A payout the bank refused for a reason that passes is not sent again until the merchant registers another account.
- A payment the ledger refuses to pay out, such as one answered `PAYOUT_RECORDED_OTHERWISE`, stays in the list and in the alert with no action that takes it out.
- An unconfirmed payout is not asked about while the payouts are stopped or its merchant is switched off, by a run or by a person.
- The alert fires for as long as a merchant with paid payments stays switched off.

## When to decide again

- When banking-service can be asked about a transfer without sending it: asking during a payout stop, and closing by hand on that answer.

## Links

- [#266](https://github.com/chrysaor/jaypay-rs/issues/266)
- [0050](archive/0001-0050/0050-a-remittance-the-sweep-gave-up-on-is-refunded-by-hand-with-a-coded-reason-and-a-kept-audit-row.md)
- [0051](0051-a-payment-the-sweep-gave-up-on-is-only-tried-again-by-hand.md)
