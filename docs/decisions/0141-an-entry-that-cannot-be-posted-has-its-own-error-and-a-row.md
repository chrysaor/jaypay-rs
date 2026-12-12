# 0141. An entry that cannot be posted has its own error and a row

## Release

0.19.0 (unreleased)

## Status

accepted

## Context

Decision [0138](0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md) left one thing open. An entry that is not postable failed its request with the same error as a database that is down, and left a line of the log and no row. A caller could not tell a defect that never heals from a fault that does.

No request reaches it today, because every endpoint refuses an amount of 0 before an entry is built. A defect in a builder of an entry, or a stored row with an amount nobody expects, would reach it.

[#546](https://github.com/chrysaor/jaypay-rs/issues/546) asks for an error of its own, an answer that is not retried as a fault of the store, and a row an operator sees.

## Options

1. Keep one error and add only a row.
2. An error of its own that the functions of the ledger return apart from the failure of the store, a row written after the transaction of the request rolled back, and a list for staff.

## Decision

Option 2.

- The function that turns an entry into a posting returns `NotPosted`, with the key of the entry and the reason, and not the failure of the store. Each error of a command of the ledger that posts carries it apart.
- A request answers 500 `ENTRY_NOT_POSTABLE` with the key and the reason. It is a defect of the server, so the status is 500, and the code tells a caller that the same request fails the same way.
- The table `entry_not_posted` keeps the key of the entry, the reason, where it was met and how often. The row is written after the transaction of the request rolled back, by the layer that answers, so it does not roll back with it.
- A step of the recharge that meets it writes the same row and fails with the code and the key in its error, which the list of late work shows.
- An approved resolution of a review that meets it writes the same row and stays approved and not carried out, so it is carried out once the defect is fixed.
- `GET /ledger/entries-not-posted` lists the open rows, `jaypay_entries_not_posted` counts them and `EntryNotPosted` alerts. A staff member closes a row with a reason, which the row keeps, and the same entry met again starts a new row.

## What we gave up

- The row is written after the answer was built, in a statement of its own. When that statement fails the line of the log is the only trace of that time, and the next attempt writes the row.
- A step of the recharge that meets such an entry is still tried again by its message, with the delay of the outbox. Nothing ends the attempts or moves the top-up to a review yet, which [#546](https://github.com/chrysaor/jaypay-rs/issues/546) keeps open.
- No caller reads the code yet. payment-service, remittance-service and banking-service treat the answer as any other 500 and may send the request again, which [#546](https://github.com/chrysaor/jaypay-rs/issues/546) keeps open.
- A step of the recharge writes the row on a second connection while it holds its own, so the row waits when the pool is full.
- An entry without a key has an empty key in its row, so two of them met at the same place share one row.
- The capture of a hold and the settlement of an approved action build their entries outside that function and still fail as the store does.

## When to decide again

- When the step of a saga gets a way to end its attempts and hand the item to a review.
