# 0143. Each posted entry of the ledger is told as one fact through the outbox

## Release

0.19.0

## Status

accepted

## Context

The ledger told nobody what it posted, except `wallet.recharged` for a finished top-up. [#359](https://github.com/chrysaor/jaypay-rs/issues/359) asks that each posted entry write a message of its fact to the outbox in the transaction that posts it, with a contract and a version, delivered at least once and dropped as a repeat by the id of the event, and that what the ledger published be kept with the id of each event after the outbox row is deleted. Decision [0116](../0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) checks the delivery by those ids. Decision [0108](../0.16.0/0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md) gives every event one envelope with a version.

## Options

1. One fact for each posted entry, written where every entry is recorded.
2. One fact for each command, with the entries it posted.
3. A fact of each change of a balance row.

For the key of a record and of the outbox:

1. The entry key.
2. An account of the entry.

## Decision

Option 1 of both.

- Every entry is recorded by one function of the store, and that function writes the fact `ledger.entry-posted`, version 1, to `outlast_outbox` and the id of the event to `ledger_fact` in the transaction of the entry. An entry that is not recorded writes no fact.
- The fact has the entry key, when it was posted and every line with its account, currency and amount. Its schema is `docs/events/schemas/ledger-entry-posted.v1.json`.
- The dispatcher `ledger-facts` sends it to the topic `jaypay.ledger.entries` in the envelope, with the id of the outbox message as the id of the event and the entry key as the subject and the key of the record. The topic is new, so it carries the envelope from its first record.
- `ledger_fact` keeps one row for each entry, the id of its event and when it was posted, and nothing deletes it.

The PR gives the reasons: an entry is what the ledger posted and what decision 0116 counts, a command can post several entries and a void posts none, and a key of its own for each entry keeps one posting from waiting for the facts of another in the outbox, which an account would not, since many entries touch the same account of JayPay.

## What we gave up

- The facts of one account have no order between them in Kafka, and `postedAt` gives none either: it is when the transaction began, and a transaction that began later can take the balance row first and commit first. A reader that needs the order or a balance reads the ledger.
- No service reads the topic yet. [#453](https://github.com/chrysaor/jaypay-rs/issues/453) builds the check of the delivery.
- Each entry adds a row to the outbox and a row to `ledger_fact` in its transaction.
- An entry posted before this release has no fact, and neither has one that an instance still on the previous release posts during the rollout, because only the new store writes facts. Such an entry is found as a row of `ledger_entry` without a row of `ledger_fact`, and the check of #453 has to start after the rollout or name these entries.
- `GET /money/late-work` does not list a fact that waits, because no person cancels one. The alert `OutboxMessageWaits` and the outbox gauges show it.

## When to decide again

When a reader needs the facts of an account in order, or when the record of what was published has to be bounded.

## Links

- [#359](https://github.com/chrysaor/jaypay-rs/issues/359)
- [#453](https://github.com/chrysaor/jaypay-rs/issues/453)
- [0116](../0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md)
