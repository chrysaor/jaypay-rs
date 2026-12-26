# 0256. A pass over the top-ups reads the new entries, the listed top-ups and the open findings

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The pass of wallet-service over its top-ups and the ledger, [0208](archive/0.22.0/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md) and [0209](archive/0.22.0/0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md), read every top-up and walked the whole journal of money-service every hour, payments, refunds and payouts included. Its cost grew with both, and by calculation a pass no longer ended within the two hours of its alert once about a day of 300 payments a second was in the journal. Nearly all of what it read had agreed before and could not change: a top-up that is credited, failed, rolled back or refused is moved by neither its saga nor a person.

An `ENTRY_WITHOUT_A_TOP_UP` was cleared when a walk of the whole journal no longer saw it, and was shown by what the last such walk saw. Both rules need a walk of everything.

money-service answers two more questions since [#1035](https://github.com/chrysaor/jaypay-rs/pull/1035): the entries the journal got since a place, in the order of their transactions, and the entries under named ids. The first refuses with 409 `LEDGER_WENT_BACK` and tells an `incarnation`, as the walk of the payments does.

Instances of 0.22.0 run beside 0.23.0 during a rollout and after going back, on the same row of `top_up_ledger_pass`. The table refuses `PASS` and `MISMATCH` on a pass without `walk_verified`.

A step may take a quarter of the lease, 69 seconds for two reads, one question to the ledger and three statements.

## Options

For which top-ups a pass reads:

- All, as before.
- Those begun or changed since a time. A saga has no time of its last change that a person's action also moves, and a clock is no order between instances.
- Those in a list that the statement that begins a top-up fills and the pass empties.

For how an entry without a top-up is cleared:

- By the next walk of the whole journal, which no longer runs every hour.
- By asking the ledger for the entries under its id, each pass.

For a pass that 0.22.0 and 0.23.0 move in turn:

- A new phase or a changed `CHECK`, which 0.22.0 cannot read or which needs two releases.
- No write of 0.23.0 to the columns 0.22.0 goes on from, and a column that tells whether another build moved the pass.

## Decision

- A pass walks the entries of top-ups since the place in `top_up_ledger_place`, 1,000 a page, lists the top-ups of wallet-service the entries name and keeps an entry without one as a finding. The step of the last page moves the place, only when it is still the place the pass read. A pass without a place takes the end the ledger tells as its place and walks from there.
- Then it asks the ledger about every open `ENTRY_WITHOUT_A_TOP_UP`, 200 a step, by `POST /ledger/top-up-entries-by-request-id`. The answer is what the finding shows, in `ledger` and in `ledger_walked_whole`. A finding the ledger keeps no entry of is cleared, and one whose top-up is there by now is cleared and listed. Nothing else clears a finding of this kind.
- Then it compares the top-ups in `top_up_ledger_to_compare` and those under an open finding, by the two reads of 0208, up to the last id there was when the walk ended, and looks again at those that moved.
- The statement that begins a top-up lists it, in one statement with its row of `top_up`, and a test reads the sources for a second insert. The step that judges a top-up takes it off the list when the ledger agrees and the top-up stands where nothing moves it again. Every other verdict keeps it, a top-up in review included. Migration 0015 lists every top-up of wallet-service there is.
- The list is added to and deleted from by the statement that moves the pass and checks its lease, so a step is still two reads, one question and three statements.
- A pass ends as `PASS` or `MISMATCH` only when the walk reached the end and moved the place, the end was past the place, every open entry without a top-up was asked about, nothing stayed `NOT_COMPARED`, the ledger did not go back and no other build moved the pass. The statement that ends the pass writes `walk_verified` by that rule, and nothing writes it before. The `CHECK` of the table stays.
- After a 409 `LEDGER_WENT_BACK` or another `incarnation` the step empties the place in its transaction and the pass ends `INCOMPLETE`. It still asks about the entries alone and compares the list.
- 0.23.0 writes none of `walk_after`, `walk_until`, `compare_after` and `compare_until`. Each of its steps sets `own_moved_at` to `moved_at`, and it takes no step of a pass whose `moved_at` is another: it ends it `INCOMPLETE`. A pass 0.22.0 only started is its own. `START` is the statement of 0.22.0.
- `request_id` of `top_up_ledger_finding` may be empty, because an entry may name an empty owner.
- No metric and no alert is added. `GET /wallet/ledger-passes` tells the new columns.

## What we gave up

`PASS` no longer says that every top-up of wallet-service agrees. A top-up that left the list is read again only when the walk sees a new entry of it. An entry the ledger loses later, an entry of a transaction the walk passed, and everything from before the first place are read by nothing until the slow walk over the old entries exists, which is the next change of [#899](https://github.com/chrysaor/jaypay-rs/issues/899) and belongs in the same release.

After a restore of the ledger the walk starts at the end the ledger tells then, and what the restored ledger holds before it is read by no walk.

A top-up 0.22.0 begins is not listed, and a pass of 0.23.0 compares it only when the walk sees an entry of it. A pass both releases moved ends `INCOMPLETE`, so a long rollout can fire `WalletTopUpsNotCheckedAgainstTheLedger`.

The list has no foreign key to `top_up`. Its creation would take a lock on `top_up` that waits behind every open transaction on that table and holds back each new top-up meanwhile, and it bought an exact list only against top-ups begun during the migration, which 0.22.0 begins unlisted anyway.

Four columns of the pass, `ledger_walked_whole`, the meaning of `walk_verified` for 0.22.0, `own_moved_at` and the tests with the statements of 0.22.0 stay until 0.24.0.

One question about the entries alone that fails stops that pass from asking about the findings after it. A finding of a top-up whose row is gone is read by no step.

## When to decide again

When the slow walk over the old entries is decided, which has to add to the list and to give up its lap with the place. When 0.22.0 is no longer the oldest release to go back to, and the columns kept for it can go. When the list grows by top-ups that never leave it.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0208](archive/0.22.0/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md), [0209](archive/0.22.0/0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md)
- [States](../flow-states.md#check-of-the-top-ups-of-wallet-service-against-the-ledger)
- [Contract](../api-contract.md#get-ledgernew-top-up-entries)
- [Runbook](../runbooks/wallet-top-ups.md#the-check-of-the-top-ups-against-the-ledger)
- [Limits](../limitations.md#wallet-service)
- [Retrospective](../retrospectives/2026-12-26-an-entry-with-an-empty-owner-stopped-the-pass-over-the-top-ups.md)
