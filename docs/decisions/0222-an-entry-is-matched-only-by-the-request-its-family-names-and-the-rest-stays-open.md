# 0222. An entry is matched only by the request its family names, and the rest stays open

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[0200](0200-cash-reconciliation-allocates-each-movement-once.md) matches a line of the bank with an entry of the ledger by the request, and [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md) gives it verified statements. An entry does not keep the request that moved the money at the bank. [#687](https://github.com/chrysaor/jaypay-rs/issues/687) had to say how it is found, and what happens to an entry or a line without a counterpart.

## Options

1. Name the request by the family of the entry where a test against banking-service shows the rule, and leave every other entry open.
2. Also match by amount and day where no request is known.

## Decision

Option 1. A match by amount can hide two different movements behind equal numbers, which is what the matching is there to find.

- The key and all lines of an entry have to be those of its family. A payout names a request only through its reservation.
- One open line and one open entry of a request with the same amount are matched. Several of either, or another amount, are kept open and nothing is chosen.
- Nothing is matched before the walk has read every entry there was, because a request is one to one only among all of them. The walk runs again right before the matching. It cannot see an entry of a transaction that is still open, or one behind a transaction that stays open, so one to one holds among the entries that were readable then, and a later entry of that request stays open.
- Every write holds the row of the lease, so an instance that lost it writes nothing it computed before.
- A corrected statement never changes a match. The changed or withdrawn line is opened for a review.
- The matching writes no entry and decides nothing about a balance.
- The walk of the entries gives up its place by the rule of [0216](0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md).

## What we gave up

- Ordinary payouts, remittances between members, and top-ups that were refunded or credited out of suspense leave items open for good, [flow states](../flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request).
- Nobody can close an open item or a review yet.

## When to decide again

Before an open item counts for the verdict of a day or raises an alert. The flows above then need a rule each.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0200](0200-cash-reconciliation-allocates-each-movement-once.md), [0201](0201-cash-matching-checks-the-expected-bank-statements.md), [0221](0221-the-matching-starts-at-a-compared-close-and-stops-at-the-first-day-it-cannot-verify.md)
