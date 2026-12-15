# 0161. An entry changes its balance rows last, and a payment right before its commit

## Release

0.20.0 (unreleased)

## Status

accepted

## Context

Decision [0129](0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) gave what a merchant is owed a row in `account_balance`, changed by the code of the entry before it writes its lines. Every payment to one merchant changes that one row and holds it until its transaction ends, so the payments to one merchant run one after the other. [#488](https://github.com/chrysaor/jaypay-rs/issues/488) measured it: with all payments to one merchant the stack followed 500 a second before the row and 308 after it, and 250 a second with a longer wait.

In the transaction of a payment seven statements ran between the change of the row and the commit: the three lines of the entry, the message of the fact in the outbox, the row of `ledger_fact`, the status of the `wallet_change` and the record in `ledger_command`. None of them needs the row, and none calls another service.

## Options

1. Take the row as the last statement before the commit, in the same order of accounts.
2. Add the amount in a separate row for each entry and fold it into the balance later.
3. Keep the row only for the accounts that a command decides on.

#488 names 1 as the first thing to know, and asks for a report with the options before 2 or 3, because they change the structure.

## Decision

Option 1.

- An entry writes its lines and its fact first and changes its rows of `account_balance` as its last statements, in the order of the type and the owner of the account as before.
- A change of a wallet, which a payment is, changes the wallet, sets the status of its `wallet_change`, records its command and posts its entry last, so the change of the row of the merchant is the last statement before the commit.
- The statement that changes the row still refuses, in its own condition, an entry that takes what an open hold set aside, and the transaction then ends without a change. A payout and a refund still lock the row when they decide on it, before their entry.
- A test reads the statements of a payment from the log of PostgreSQL and fails when one runs between the change of the row and the commit.

## What we gave up

- Whether this is enough for 500 payments a second to one merchant is not measured yet. The payments to one merchant still wait for each other from the change of the row to the commit.
- A payout, a refund and the capture of a hold still run statements after they take the row.

## When to decide again

When the load of #488 is run again and the stack still does not follow 500 payments a second to one merchant. The report with options 2 and 3 comes first then.

## Links

- [#488](https://github.com/chrysaor/jaypay-rs/issues/488)
- Decision [0129](0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md)
