# 0063. A payout whose payment debit the ledger does not hold is refused, not filled in

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`POST /ledger/payouts` of money-service opened the payables of a merchant from the bank with an `opening:payment:<paymentId>` entry whenever the entry under `debitRequestId` did not credit them, whatever the reason. It was made for payments taken before the migration `V2` started the ledger, and it also covered a later payment whose debit entry was missing, so a payment that the ledger did not know was filled in and nobody noticed. [#284](https://github.com/chrysaor/jaypay-rs/issues/284), from the review of 2026-12-06, asks that the opening entry is written only for a payment from before the ledger, that any other payment whose debit entry is missing or does not match the merchant, the amount or the fee is refused with a reason of its own, gets a named state on the list of unpaid payments and raises an alert. The owner decided that every merchant must be able to check that its sales and its payouts are right, that nothing may be missing without the system noticing, that money must not be left in a state nobody can trace, and that the data the Java version left need no longer be considered.

## Options

- Keep the opening entry for a payment from before the ledger, told apart by a time, such as the `requested_at` of its `wallet_change` row against the earliest `recorded_at` of `ledger_entry`, and refuse every other payment.
- Write no opening entry any more, and refuse every payout whose payment debit the ledger does not hold as asked.

## Decision

- money-service writes no opening entry. A payout is recorded only when the entry under `debitRequestId` debits a wallet and credits the payables of the merchant by the payout, and the fee revenue by the fee when payment-service sends `fee`. Otherwise it answers 409 with `PAYMENT_DEBIT_NOT_IN_LEDGER`, `PAYMENT_DEBIT_FOR_ANOTHER_MERCHANT`, `PAYMENT_DEBIT_OF_ANOTHER_AMOUNT` or `PAYMENT_DEBIT_OF_ANOTHER_FEE` and writes nothing. A payout that is already recorded answers as before, before the debit is read, so a payout recorded with an opening entry by an earlier release is still repeated and confirmed.
- Only a database that the Java version filled before `V2` holds payments from before the ledger, and the owner decided that such data need no longer be considered. Every database that the Rust version creates has the ledger before its first payment. A time that tells a payment from before the ledger is read from two clocks and from data this version never wrote, and a wrong reading would fill in a payment silently, which #284 forbids. A refusal of such a payment is listed and alerted, so it is found either way.
- payment-service sends `fee` with the payout, stores the reason of the refusal as `settlement_hold`, lists the payment with that reason on `GET /settlement/unpaid-payments`, and sends nothing to the bank. Another refusal stays `LEDGER_REFUSED`.
- The alert `PaymentDebitDoesNotMatchTheLedger` fires as soon as a payment waits for one of the four reasons, because each says that money moved past the ledger or a request does not match it, and the next run cannot change that.

## What we gave up

- A payment taken before `V2` and not paid out is refused as `PAYMENT_DEBIT_NOT_IN_LEDGER`, and no action takes it out of the list.
- A payment-service of the release before sends no `fee`, so during a rollout the fee of its payouts is not compared.
- The four reasons stay on the list until the ledger records the payout. Nothing in the console corrects the ledger or the payment.

## When to decide again

- When an operator needs an action that corrects the ledger or the payment of a refused payout.

## Links

- [#284](https://github.com/chrysaor/jaypay-rs/issues/284)
- [0058](0058-a-paid-payment-that-is-not-paid-out-is-listed-with-its-reason-and-a-payout-is-only-asked-again.md)
