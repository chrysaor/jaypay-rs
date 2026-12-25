# 0221. The matching starts at a compared close and stops at the first day it cannot verify

## Release

0.22.0 (unreleased)

## Status

accepted. [0224](0224-a-day-the-pass-cannot-verify-holds-only-itself.md) replaces what it says of a day that cannot be verified, of a day that does not open with the close before it and of `FINAL_DAY_CORRECTED`. The start is as it says.

## Context

[0201](0201-cash-matching-checks-the-expected-bank-statements.md) lets money-service match cash only against a verified chain of statements, and [0220](0220-the-list-of-the-bank-is-kept-apart-and-an-answer-that-contradicts-it-replaces-nothing.md) gives it the list of the statements the bank issued. [#687](https://github.com/chrysaor/jaypay-rs/issues/687) still had to say which close the chain starts from, and what happens to a day that cannot be verified.

## Options

For the start:

1. The close of the bank for a day whose balance was already compared, taken by money-service itself.
2. A close that a person enters with a reason.

For a day that cannot be verified:

1. Skip it and go on with the later days.
2. Stop at it, and say which day and why.

## Decision

The start is taken by money-service, which the owner chose. The pass stops at the first day it cannot verify.

- `cash_genesis` is written once, from the newest compared day that the list of the bank names. It keeps the close of the bank and the ledger balance of the same basis, with the cut-off and the watermark that say which entries are in it.
- A statement is pinned in `cash_statement_pin` only when it is the listed one, was read whole and opens with the close of the day before. A corrected statement is a new row.
- The first day that cannot be verified, and every later one, is not pinned. A pinned day that no longer opens with the close before it, because the bank corrected only the day before, is such a day too, and its old pin stays. `cash_pass` keeps the day, the reason and since when. A day the list leaves out, or one in `disagreements`, is such a day and not an empty one.
- The day of the start, and a pinned day before the watched days, is final. When the list names another document for it, the pass stops with `FINAL_DAY_CORRECTED`.
- The pass decides nothing about a balance. The daily comparison still does.

## What we gave up

- Nothing but the list naming the kept document again moves the pass on from `FINAL_DAY_CORRECTED`. The bank can correct the day of the start while it is still watched, so the pass can stop soon after its start. A way out has to exist before the matching decides anything.
- One bad day holds back every later day, also when those are right.

## When to decide again

Before the matching takes the place of the daily comparison, and when a real bank is connected. The start then needs the confirmation of a person.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0200](0200-cash-reconciliation-allocates-each-movement-once.md), [0201](0201-cash-matching-checks-the-expected-bank-statements.md), [0220](0220-the-list-of-the-bank-is-kept-apart-and-an-answer-that-contradicts-it-replaces-nothing.md)
