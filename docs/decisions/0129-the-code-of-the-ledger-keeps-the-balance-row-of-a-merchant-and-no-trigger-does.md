# 0129. The code of the ledger keeps the balance row of a merchant, and no trigger does

## Release

0.18.0

## Status

accepted

## Context

Decision [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) gives the wallet of a member and the payables of a merchant a balance row, and [#356](https://github.com/chrysaor/jaypay-rs/issues/356) is that step. A wallet has had its row from the start, and the code that writes an entry changes it in the same transaction. What a merchant is owed was only the sum of the lines of `MERCHANT_PAYABLES`.

A release is rolled out while the release before it still serves requests on the same database. The release before writes the lines of a payment and knows nothing of a new row, so the question was who adds a line to the row.

## Options

1. A trigger on `ledger_line` adds each line to the row. The row is right whichever release wrote the line, also after a release is taken back, and a later step can rely on the row in the same release.
2. The code that writes the entry changes the row in the transaction of the entry, as it does for a wallet. The release before leaves the row behind while both run, so this release only writes the row and compares it, the row is counted again from the journal once the release before is gone, and a later release is the first that decides on it.
3. The row holds the sum up to a line and a read adds the lines after it. The row then puts nothing in order and cannot carry a constraint.

## Decision

Option 2. The owner chose it because with a trigger a part of the logic of the ledger stays in the database and not in the code of the service, and accepted one more release for it.

- Table `account_balance`, one row for each `(account_type, account_owner, currency)` with `booked`, `reserved` and the time of its last change. Its key is the identity of an account. Only `MERCHANT_PAYABLES` has rows. `booked` is what the merchant is owed, the lines of the account with their sign turned.
- `wallet` stays the row of a wallet and gains `reserved` and `currency`.
- `ledger_line`, `wallet` and `account_balance` have a column `currency` with the default `KRW`, the one currency the service has. Nothing converts a currency.
- An entry changes its rows before it writes its lines, in the order of the type and the owner of the account, after the row of the wallet. Since decision [0161](0161-an-entry-changes-its-balance-rows-last-and-a-payment-right-before-its-commit.md) an entry changes its rows after its lines, as its last statements, in the same order.
- The migration fills `account_balance` from the journal.
- `GET /ledger/reconciliation` answers the accounts whose `booked` differs from the sum of their lines, and the gauge `jaypay_ledger_mismatched_account_balances` counts them.
- 0.18.0 ends with this step. The steps of the ledger that follow, from [#357](https://github.com/chrysaor/jaypay-rs/issues/357), are in 0.19.0.

## What we gave up

- In 0.18.0 no command decides on the row of a merchant. A payout is still checked against the entry of its payment.
- The row of a merchant has no constraint that keeps it from going below 0 in this release, because a row the release before left behind would refuse a payout that is owed.
- While 0.17.0 and 0.18.0 run together, and after 0.18.0 is taken back, a row differs from its lines until it is counted again.
- Every payment to one merchant changes one row, so the payments to one merchant wait for each other until their transaction ends. Decision [0161](0161-an-entry-changes-its-balance-rows-last-and-a-payment-right-before-its-commit.md) moved the change of the row to the last statement before the commit of a payment.

## When to decide again

- When a release that decides on the row has to run next to one that does not write it.
- When the payments to one merchant wait on its row long enough to show in the load test of [#155](https://github.com/chrysaor/jaypay-rs/issues/155).

## Links

- [#356](https://github.com/chrysaor/jaypay-rs/issues/356)
- Decision [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md)
