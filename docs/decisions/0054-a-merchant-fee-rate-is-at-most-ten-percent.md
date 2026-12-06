# 0054. A merchant's fee rate is at most ten percent

## Release

0.15.0 (unreleased)

## Status

accepted

## Context

`PUT /merchants/{merchantId}` took a fee rate from 0 to 10000 basis points, as the Java version did. At 10000 the payout of a payment is 0. money-service records no ledger line of 0, so the settlement could not record such a payout, logged a warning on every run and left the payment `PAID`, in no list and no alert. The property test of [#250](https://github.com/chrysaor/jaypay-rs/issues/250) found it, [#254](https://github.com/chrysaor/jaypay-rs/issues/254).

Only a rate of exactly 10000 gives a payout of 0: the fee is rounded down to a whole won and a price is at least 1.

## Options

- Settle a payment whose payout is 0 without a transfer and without a ledger payout.
- Refuse a fee rate of 10000 and take up to 9999.
- Refuse a fee rate above what a payment fee is in practice.

## Decision

A fee rate is a whole number of basis points from 0 to 1000, 10%. A higher one answers 400 `INVALID_FEE_RATE`.

- No contract gives a merchant nothing, so a path that settles a payout of 0 would serve a case that does not exist.
- The fees that payment companies publish are far below the limit. The weighted average the Financial Supervisory Service published for 17 electronic payment companies in Korea for March to August 2026 is 1.68% for a payment from a prepaid balance and 2.00% for a card payment. Guides for card processing abroad name 1.5% to 3.5%.
- 10% leaves room above those and still refuses 10000 typed for 1000.
- JayPay takes a fee for a payment, not a commission for a sale, so a rate of tens of percent has no use here.

The owner chose 10% on 2026-12-06.

## What we gave up

- The same request as the Java version at 0.9.0 answered: a rate from 1001 to 10000 was stored there and is refused here.
- A merchant record that already holds a higher rate keeps it. Nothing changes a stored rate, and no constraint is added to the column, because a release only adds to the schema. A payment of a record at 10000 still never settles.
- The limit is a constant in the code, not a setting.

## When to decide again

- A merchant has to pay a commission above 10%, for example when JayPay sells for merchants and not only takes their payments.
- A stored record holds a rate above the limit in an environment that matters.

## Links

- [#254](https://github.com/chrysaor/jaypay-rs/issues/254)
- [Payment fees of electronic payment companies, March to August 2026, as reported](https://www.intn.co.kr/news/articleView.html?idxno=3000682)
