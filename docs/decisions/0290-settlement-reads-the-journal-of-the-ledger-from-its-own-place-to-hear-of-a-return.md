# 0290. Settlement reads the journal of the ledger from its own place to hear of a return

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

A bank can give a payout back long after it moved. payment-service heard of it by asking the ledger about every settled prepared payout in every run, one `POST /ledger/payouts/outcome` each, in random order and for at most 30 seconds. The work grows with every payout that ever settled, although a return is rare. Once 30 seconds no longer reach all of them, the news of a return comes later the more payouts there are, and the new payouts of the run wait behind the questions.

The ledger books a return and its entry `returned:payout:<paymentId>` in one transaction, and `GET /ledger/payment-entries` tells the entries since a place, with what a reader needs to see that none was left out. The hourly check of the payments reads it already. That check took a payout the ledger had returned and payment-service had not for one under way, for as long as it lasted.

## Options

- Read the event the ledger already sends to Kafka for each entry. payment-service cannot tell an event that was lost from one that never was, so it would need the walk of the journal behind it anyway, and a consumer, an inbox and an alert beside it.
- Stop asking about a payout some days after it settled. A later return is then never heard of, and no bank told us the longest time.
- Let the hourly check record the return. A check that writes what it checks finds nothing, and staff can pause it for seven days.
- Read the new entries of the journal in each settlement run, from a place of its own.

## Decision

The last one. The owner approved the design that reads by a place on 2026-12-28.

Each run reads the pages after its place, up to 1,000 entries each, before it asks about the claimed payments. One transaction sets `payout_preparation.return_told_at` for the claimed payments whose return the page tells and moves the place, the one row of `payout_return_walk`, only while its `revision` is the one the run read. So the place never passes a return that is not marked, and of two instances with the same page one moves it. No transaction is open while the ledger is asked.

A run then asks about the claimed payments without an outcome, as before, and of the settled ones only about those with `return_told_at` and without `return_number`. The number of the return comes from the outcome of the ledger alone. The entry only says that it is worth asking.

A page moves the place only when it adds up and tells `payoutEntries`. Otherwise the row keeps why in `held_by`, and the run counts as `RETURNS_UNREAD` in `jaypay_settlement_runs_total`. After a 409 `LEDGER_WENT_BACK` or another incarnation the place is given up for good and the next run reads from the first entry, which is also how the first walk starts.

The hourly check now takes a return for a step under way for one hour only. After that a payment whose movement alone payment-service keeps is an `ENTRY_OF_A_PAYOUT_NOT_MADE`, with the alert that kind already has. `POST /ledger/payment-records` does not tell when a return was booked, so the walk of the check keeps `recordedAt` of the entry in `payment_ledger_late_payout.returned_at`. When a step sees a return no walk told, as in the lap over the old payments, it lists the payment and the hour counts from then.

Migration 0067 adds two columns that can be null and the table, and 0068 the index. The index has a transaction of its own, so the lock that also stops reads of `payout_preparation` ends before the table is read. On 5,000,000 rows the column took 1 millisecond and the index half a second, in which writes of preparations wait. payment-service of 0.22.0 runs on this schema: it claims a preparation with the same statement, asks banking-service about every claimed one and records neither an outcome nor a return, so beside this release and after a return to it nothing is recorded twice, and the first run of this release reads the journal from the start.

## What we gave up

- The news of a return waits for the next run and for the oldest transaction that is open in the ledger. The Kafka event would come sooner, and can be added later as a signal to read now.
- Each entry of the journal is read once by settlement, also those of other flows, and the first walk and each one after a restore reads all of it, over several runs when the journal is long.
- A ledger that was restored without a new incarnation and whose transaction ids passed the place answers as if nothing happened. Asking about every payout did not have this gap. The hourly check finds such a return in its lap, and only a new incarnation makes settlement record it.
- No alert watches the place itself. A return that is missed shows after an hour, and a settlement that stands still for an hour lets every return of that hour show.
- A payout the ledger closed is still asked about in every run, [0286](0286-payment-service-reads-that-the-ledger-closed-a-payout-and-takes-it-to-no-sender.md), because a closing has no entry in the journal.

## When to decide again

When the ledger keeps the changes of a payout in an order of their own, for which the payouts sent again in 0.24.0 may be the reason: the place could then cover closings too. When 30 seconds are too late for a return, or a walk of the whole journal takes too long after a restore.

## Links

- [#1088](https://github.com/chrysaor/jaypay-rs/issues/1088)
- [The walk of the journal](../api-contract.md#get-ledgerpayment-entries)
- [Settlement and payout](../flow-states.md#settlement-and-payout)
