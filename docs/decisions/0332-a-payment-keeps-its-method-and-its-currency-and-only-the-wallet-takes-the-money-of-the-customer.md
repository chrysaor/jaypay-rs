# 0332. A payment keeps its method and its currency, and only the wallet takes the money of the customer

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

Every payment so far is taken from a wallet in KRW, and nothing in the `payment` row said so. The code spelled `KRW` in four places, two of them constants of their own, and the check against the ledger wrote it beside every payment it read. A payment by another method or in another currency would have been read as a wallet payment in KRW.

The port `Wallet` had eleven methods. Two take money from the customer. The other nine record payouts, make batches, record refunds and read the ledger, and they stay the same for every method.

## Options

For the columns:

- Nullable columns that a later release fills. Every reader then needs a meaning for the empty value.
- Columns that are not null, with the defaults `WALLET` and `KRW`. Both are true of every payment there is, and 0.23.0 writes and reads the table without naming them.
- A table of payment attempts. A wallet payment has one debit, so each payment would have one row in it.

For the boundary:

- One trait for every method, with authorize, capture and void. The wallet has no authorization and would answer calls that nobody sends.
- One port for each method, with the calls that method has, and a `match` on the method of the payment where the service takes money.

## Decision

The second of each, step 2 of the plan the owner approved for [#291](https://github.com/chrysaor/jaypay-rs/issues/291).

- Migration `0087` adds `payment_method` and `currency`, and `0088` validates their checks. They are two files because each runs in a transaction of its own. On 2,000,000 rows in PostgreSQL 18, `0087` held its exclusive lock for 3 ms, and one file that did both held it for 212 ms. `0088` reads the table beside writers.
- `PaymentMethod` and `Currency` are enums with one value each. A stored value they do not have is an error of the read and never a default. The check against the ledger reports such a payment as not read.
- `NewPayment` carries both, so a repeated request is the same request only when they are the same too. The routes write `WALLET` and `KRW`. No request and no answer changes.
- The port `Wallet` keeps `debit` and `void_debit`. `MoneyLedger` has the rest. Both are calls to another service, and `MoneyService` implements both, because the wallet and the ledger are both in money-service.
- The service matches on the method in two places, the debit and its void. A new method does not compile until both say what it does.
- A debit, a void or a refund that money-service tells in another currency concludes nothing. The payment stays `REQUESTED` and is asked about again. The refund waits for a person, as after any answer that names other facts. A payout and a batch in another currency are refused as before.
- A method implements authorize and capture only if it has them, in a port of its own. None is written now.

## What we gave up

The answers of money-service to a debit, a void and a refund name no currency today. An answer without one counts as the currency of the payment, so the comparison only acts once money-service names it. Until then the [check against the ledger](../flow-states.md#check-of-the-payments-against-the-ledger) is what compares the currency, after the fact.

The sums in SQL and the choice of the payments of a batch do not look at the currency. The check on the column keeps every row in KRW, which makes them right.

A `match` with one arm decides nothing today.

## When to decide again

When a second currency is allowed: every sum, the limits and the key of a batch need it first. When a method is added that takes money in more than one step: it needs its own table of attempts.

## Links

- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
- [0331](0331-the-payment-of-the-customer-and-the-payout-of-the-merchant-are-read-apart.md)
- `backend/services/payment-service/tests/method_and_currency.rs`
