# 0223. Two items the bank has no other side of are closed by the records of their business

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

[0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md) matches an entry with a line of the bank by the request and leaves the rest open. It gave up four ordinary flows, which leave items open for good although nothing is wrong, and said they need a rule each before an open item counts for a day. [#687](https://github.com/chrysaor/jaypay-rs/issues/687) asks for that rule now for three of them: a remittance between members and its refund, a top-up that was held and then credited, and a top-up that was given up and refunded by the bank before any entry, with a hold that comes after it.

The owner set the conditions. Two items are closed only when the business, the amounts, the currency, the kind and the final status all agree, and stay open when one differs or cannot be read. The final status is read from the records of the business. One table holds the evidence of every kind. No alert, gauge, page or path for staff is added, and no state. A payout stays open until its evidence is recorded, [#731](https://github.com/chrysaor/jaypay-rs/issues/731).

## Options

1. Close the two items as a pair by the records of the business, `wallet_change` and `ledger_command`, in the pass that matches.
2. Close them by their amounts and keys alone.
3. Leave them open and have the reader of the open items leave them out.

## Decision

Option 1. The keys and the amounts say what was posted, not that the business ended, and the owner asked for the final status from the records. Option 3 keeps open rows for good, which the look reads again each time.

- Both legs of a remittance between members have a row of `wallet_change` and one of `ledger_command` each, which `tests/bank_request_ids.rs` holds against the running services. The same holds for the refund and for a top-up, whose one command names the entries of every step.
- A pair needs all five: the same business by the exact keys, amounts that add up to 0, `KRW` on both, the kind of the rows and the commands with entries that have exactly the lines of their families, and the final status of the rows and the commands. [Flow states](../flow-states.md#lines-of-the-bank-and-entries-of-the-ledger-matched-by-request) has the table of the kinds.
- The spelling of a key, such as `remittance-<id>-decrease`, only finds the candidate entries. Nothing is closed by it and it picks no kind: `cash_item.pair_key` is the top-up the suspense line of the entry names, the request its row of `wallet_change` refunds, or its own key, and every candidate is held against the rule of a remittance and then against the rule of a top-up, which read the operation of the command, the kind of the change and the accounts of the entry. So a top-up whose id is spelled like the key of a remittance is paired like any other. A line of the bank has no such key: its candidate is the open line whose request is exactly its own followed by `-refund`, so the id of a top-up is never taken apart, and a top-up whose id ends in `-refund` is paired like any other.
- Migration `0080` fills no `pair_key` of a row that is there. `cash_item` came with migration `0078` of the same release, so a database that comes from 0.21.0 has no row in it.
- A top-up without an entry is paired only while its row of `wallet_change` is locked, so no hold is posted between the check and the pair. The other kinds rest on entries and records that are there, and lock no row of `wallet_change`.
- The two lines of the bank of a refunded top-up are read again and held against their pins, under the locks of their days, like a match.
- `cash_internal_pair` is the one table. It names the business, the two items, the entry, line and transaction id of each leg or the transaction number, the request, the time and the revision of the statement of each line. The status is not kept: the kind says which one was read. The service only inserts into it.
- The pairs are closed after the second walk of the entries and before the requests are matched, and the open items of the requests of a pair are judged again in the same look.
- A line of a pair that the bank corrects later is opened for a review like a matched line. The pair stays.
- A business has one pair of a kind. Two more items of it, as a charge and a refund the bank lists again under other numbers, stay open, and the look goes on.
- An item that fits no pair keeps the state it had. No state says that a pair was refused.

## What we gave up

- Nothing marks a candidate that was looked at, so one that waits is read again in every look, and only the newest 5000 are read, [limitations](../limitations.md#money-service).
- A pair is found only while both items are open. A refund that comes after a remittance was paired with its credit stays open.
- One row of `cash_internal_pair` cannot be held against another by the database: that an item is in one pair only is held by closing both items in the transaction of the pair.
- Payouts stay open.
- An entry that a build of `develop` kept before migration `0080` has no `pair_key` and stays open.

## When to decide again

When the evidence of a payout is recorded, [#731](https://github.com/chrysaor/jaypay-rs/issues/731), and before an open item counts for the verdict of a day.

## Links

- [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- [0200](0200-cash-reconciliation-allocates-each-movement-once.md), [0222](0222-an-entry-is-matched-only-by-the-request-its-family-names-and-the-rest-stays-open.md)
