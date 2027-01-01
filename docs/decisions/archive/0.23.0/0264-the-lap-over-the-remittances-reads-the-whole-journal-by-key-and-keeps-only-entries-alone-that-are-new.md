# 0264. The lap over the remittances reads the whole journal by key, and keeps only entries alone that are new

## Release

0.23.0

## Status

accepted

## Context

The lap of [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md) read the old remittances and left the journal for a change of its own. Until then an entry that names a remittance remittance-service does not have was found only by the walk of the new entries, so one from before the first place of the walk, or from before the place the walk took after the ledger went back, was found by nothing.

Since [0263](0263-a-finding-of-a-remittance-is-accepted-as-it-is-shown-and-an-entry-alone-only-after-the-ledger-was-asked.md) an `ENTRY_WITHOUT_A_REMITTANCE` is accepted only when a step asked the ledger for every entry of its id, and the walk that sees an entry of an accepted one replaces what the finding shows by the keys it walked, so the acceptance no longer counts until the ledger was asked again. That is right for the walk, which reads an entry once, when it is new. A lap reads the same old entry in every lap.

## Options

For what money-service reads:

- The four ranges of keys that begin with `remittance-`, `confirmed:remittance-`, `not-paid:remittance-` and `recovered:remittance-`. It reads only entries of remittances. It misses an entry that names a remittance by a line on `BANK_TRANSFER_CLEARING` or `PAID_AHEAD_OF_BANK`, or by the wallet change under its key, which the walk of the new entries does name, and a range of text depends on the collation of the database.
- The whole journal in the order of its keys, naming an entry by the rules of the walk of the new entries, as `GET /ledger/top-up-entries` does for wallet-service. It reads the entries of every flow.

For an entry alone the lap sees:

- Keep it by the statement of the walk. A finding that is open already gets the walked keys in place of the whole answer, so an accepted one opens again in every lap and waits a pass for the ledger.
- Insert a finding only when the id has none that is open, and change no open one.
- Ask the ledger by id in the step of the lap. That is a second question in a step.

For a money-service that does not know the route:

- End the lap after its remittances. Each lap would then end without the journal and say that it read everything.
- Hold the lap at the end of its remittances with the answer in `held_by`, as for a ledger that does not answer.

## Decision

- money-service answers `GET /ledger/remittance-entries`: a page reads up to `size` entries of `ledger_entry` after `after` up to `until` in the order of the keys, by its primary key, and answers those that name a remittance by the rules of `GET /ledger/new-remittance-entries`, without lines. `until`, `next`, `read`, `counted`, `countedOfRemittances` and `watermark` are those of `GET /ledger/top-up-entries`. Only remittance-service may ask. No index is added: a test asks PostgreSQL for the plans.
- A lap that read its last remittance moves its place to `remittances_until` and does not end. Each step after it asks for 1,000 entries, reads which of the ids are remittances, and inserts an `ENTRY_WITHOUT_A_REMITTANCE` with the walked keys for each id that is none and has no open finding. A finding that is open is not changed: every pass asks the ledger about each open one by its id anyway, so what it shows is newer than what the lap walked, and an entry posted since is seen by the walk of the new entries, which does open it.
- A finding the lap inserted shows walked keys only, so it is refused with `FINDING_NOT_ACCEPTABLE` until the next pass asked the ledger about it.
- An entry of a remittance that exists lists nothing. The first half of the lap compared that remittance.
- The lap keeps `entries_until`, the end the ledger told on the first page, and `entries_read_to`, and the last page ends the lap. The statement that moves the pass adds to `entries_walked` and `entries_of_remittances` of the pass and to `entries_read` of the lap and moves the place from the place the step read from. A step is two reads, one question and two statements.
- A page the ledger does not answer, answers wrongly or answers 404 holds the lap: one transaction writes why into `held_by` and ends the pass, which ends by what its own hour showed. money-service is deployed first. With an older one no lap ends and none begins, and the hourly passes go on.
- Migration 0013 adds `entries_until`, `entries_read_to` and `entries_read` to `remittance_ledger_lap`, and two constraints: no place among the entries before the remittances are read, and none without an end. 0.22.0 has no check of the remittances and runs on it.
- `lap` in `GET /remittance/ledger-passes` gains `reads` and `entriesRead`, and the page says which half the lap reads.

## What we gave up

The second half of a lap grows with the whole journal and not with the remittances: money-service reads the entries of payments, payouts and top-ups to leave them out, 1,000 a step.

An entry alone the lap found waits for the next pass before anybody can accept it, up to an hour.

The lap reads the journal as it was when it asked for its first page of entries. An entry posted later is left to the walk, and to the next lap.

A lap after the ledger went back finds an old entry alone only after it read every remittance.

How long a lap takes is still not measured, and nothing alerts on a lap that is held, also not on one held by an old money-service.

## When to decide again

When the journal is so large that the second half of a lap takes longer than a loss may stay unseen. When money-service keeps the flow of an entry in a column, so that a range can be read. When the three engines share their code.

## Links

- [#899](https://github.com/chrysaor/jaypay-rs/issues/899)
- [0258](0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md), [0262](0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md), [0263](0263-a-finding-of-a-remittance-is-accepted-as-it-is-shown-and-an-entry-alone-only-after-the-ledger-was-asked.md), [0265](0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md)
- [Contract](../../../api-contract.md#get-ledgerremittance-entries)
- [States](../../../flow-states.md#check-of-the-remittances-of-remittance-service-against-the-ledger)
- [Runbook](../../../runbooks/remittances-against-the-ledger.md#the-lap-over-the-old-remittances)
- [Limits](../../../limitations.md#remittance-service)
