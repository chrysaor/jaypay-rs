# 0116. The delivery of the facts of the ledger is checked by the ids of the events, not by their count

## Release

0.17.0

## Status

accepted

## Context

Decision [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) makes money-service the ledger, and [#359](https://github.com/chrysaor/jaypay-rs/issues/359) makes it publish each posting as a fact. Nothing checks that every fact reached each consumer. The first proposal was to compare the count of journal entries with the count of events a consumer received. The review of the ledger plan of 2026-12-09 refused it: one missing event and one repeated event give the same count, one entry can publish several events, and an event of a hold has no entry.

## Options

- **Compare counts and sums for a window.** Simple and stores almost nothing. A missing and a repeated event cancel, and it does not say which event is missing.
- **Compare the ids of the events published with the ids each consumer applied.** Names the missing and the repeated ids. Needs a record of what was published that outlives the outbox row, and a record of what each consumer applied.
- **The ids, and the totals for each currency.** Also finds an event whose id is right and whose amount is not. The service has one currency.

## Decision

The check compares ids. The ledger keeps the id of each event it published after the outbox row is deleted, each consumer keeps the ids it applied, and a check names the ids that are missing and the ids applied twice, for one window or up to one watermark. The totals for each currency are added when there is a second currency. The owner accepted this on 2026-12-09. The check reads and never changes the ledger. [#453](https://github.com/chrysaor/jaypay-rs/issues/453) builds it.

## What we gave up

- A table of what was published, which grows with every fact.
- The simple comparison of two numbers.

## When to decide again

When a second currency arrives, for the totals. When the record of what was published has to be bounded.

## Links

- [#453](https://github.com/chrysaor/jaypay-rs/issues/453)
- [#359](https://github.com/chrysaor/jaypay-rs/issues/359)
- [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
