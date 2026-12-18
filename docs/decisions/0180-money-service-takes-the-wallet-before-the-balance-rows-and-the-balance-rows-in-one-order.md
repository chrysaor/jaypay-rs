# 0180. money-service takes the wallet before the balance rows, and the balance rows in one order

## Release

0.21.0

## Status

accepted

## Context

A payment changes the wallet of the payer and then the balance row of the merchant. A refund of a payment locked the balance row of the merchant first, to check the holds, and changed the wallet after, so a payment and a refund of the same payer and merchant at once could deadlock and one of them answered 503 `RECORD_BUSY`, [#680](https://github.com/chrysaor/jaypay-rs/issues/680). Reading every lock of money-service for the issue found a second case: an adjustment locked only the balance rows it takes money from to check the holds, and every row it writes later. An external review on 2026-12-19 corrected the second case: two adjustments cannot meet, because each takes the exclusive lock of a correction first, but an adjustment and the capture of a wallet hold whose counter lines credit two merchants can. It also found that a row that does not exist yet carries no lock, so a check that reads it as absent reserves nothing. A test reproduced both deadlocks against PostgreSQL before the change.

## Options

1. Move the check of the holds of the refund after the change of the wallet.
2. Turn every other command around, balance rows before the wallet.
3. One function takes every balance row an entry writes, in one order, before the holds are checked, and the check reads what it took.

The owner chose 3 with the recommendations of the review. Option 1 fixes the refund only, and the refund commits when it refuses for a hold, so the wallet cannot be changed before the check. Option 2 changes four commands instead of one and holds the balance row of a merchant longer at every payment.

## Decision

- After the prefix of its path, a transaction of money-service takes the wallet before any balance row, and the balance rows in the order of their account type and owner, compared as text. The order is the one of the first lock of each row, and an insert that can wait counts as a lock.
- Before a refund or an adjustment checks the holds, `claim_balance_rows` takes every balance row its entry writes, in that order, including a row whose change is zero. A missing row is inserted with nothing booked and then locked, before the next row is taken.
- The check of the holds is a function of the entry and the rows it took, and answers nothing when the rows are not the ones the entry writes, in their order.
- A refund of a payment locks the wallet of its payer before the check, without changing it. A payer without a wallet row keeps the outcome of before, because no command that creates a wallet row writes a balance row.
- A payment, the capture of a hold and a payout keep their statements: they already take the wallet first and at most the rows of `record` in order, or one balance row.
- No new retry. A deadlock is still counted in `db_deadlocks_total` apart from a lock timeout, and both still answer 503 `RECORD_BUSY`.

## What we gave up

- A refund and an adjustment insert a missing balance row before the check. A refusal rolls it back, but it is written for a moment by a request that may be refused.
- The order is checked by tests of the paths there are, not by the type system: a new command that locks a balance row by itself is found by review and by `tests/lock_order.rs`.

## When to decide again

- When a command changes two wallets, or a balance row is kept for another account type.
- When the check of the holds moves into the statement that writes the rows.

## Links

- [#680](https://github.com/chrysaor/jaypay-rs/issues/680)
- [0179](0179-an-adjustment-request-is-one-row-decided-once-and-its-state-is-read-from-the-ledger.md)
