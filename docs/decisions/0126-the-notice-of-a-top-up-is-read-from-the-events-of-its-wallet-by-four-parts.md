# 0126. The notice of a top-up is read from the events of its wallet by four parts

## Release

0.17.0

## Status

accepted

## Context

A credited top-up was told on `jaypay.wallet.recharged` through a row of `outlast_outbox`, which a sender locked, sent and deleted. The wallet wrote the event `wallet-charged-from-bank` in the same transaction, so the fact was stored twice, and nothing but the outbox row left the service.

[#159](https://github.com/chrysaor/jaypay-rs/issues/159) asks for a reader that leases a partition of the log of events, keeps one position for it and reads in batches without locking or deleting a row, and for `wallet-recharged` to come from that reader. The owner decided on 2026-12-08 that the events are a history and a source of facts for other services, and do not decide the balance, decision [0087](archive/0051-0100/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md).

## Options

1. One reader for all events.
2. A reader split into parts by a hash of the stream, each part with a position and a lease of its own, `outlast::relay`.
3. Parts that own a range of positions of the log.

## Decision

- Option 2, with four parts. A wallet belongs to one part by a hash of its stream, so the notices of a member leave in the order of their events, and a second instance takes a part over when the lease of the first ends. Every instance runs a runner for each part.
- A part reads up to 100 events, gives its connection back, sends the notices among them to Kafka in one request for each partition of the topic, and takes a connection again to move its position once, on the condition that it still holds its lease. It is a relay of `outlast` and not a projection: a projection calls its handler inside the transaction that moves the position, so a part held one of the 10 connections of the service for as long as Kafka took to answer. The review of the restarts under load, [#468](https://github.com/chrysaor/jaypay-rs/issues/468), named that as the first thing to change before this is merged.
- The `messageId` of a notice is the id of its event, so a notice that is sent twice is counted once by its reader, as before.
- An event carries `toldFrom: events` in its metadata when this release wrote it. The reader tells only such events. The release before wrote the event without it and a row of the outbox, which the sender of the outbox still sends, so during a rolling deployment each top-up is told once.
- The sender of the outbox for `wallet-recharged` stays, for the rows of the release before and for a notice that was set aside and is sent again, decision [0115](0115-a-notice-of-a-top-up-that-kafka-never-takes-is-set-aside-and-sent-again-with-its-first-id.md).
- `GET /ledger/wallet-events/mismatches` also names the wallets whose events do not add up to the lines of their account in the ledger.

## What we gave up

- A notice that Kafka does not take can no longer be set aside. Its part stops at it, and the notices of the other members of that part wait behind it. `RechargeNoticesStopped` and `RechargeNoticesWait` say so, and no person can skip an event.
- Four is not measured. The number is in the name of each part, so another number starts every part at the first event and sends every notice again. The reader of the notices forgets a `messageId` after 30 days, so the notices older than that would be counted twice.
- Each part reads every event, also those that are no notice.
- A part whose lease ended while Kafka was slow has sent its notices, and the part that took over sends them again. The reader counts a `messageId` once, and can see an older notice of a member after a newer one.
- A send of a read that fails is sent again as a whole, also the notices of it that Kafka took.
- A notice leaves up to a second after its commit, the poll of its part, and later while a transaction stays open in the database, because the reader passes no event of a transaction that is still open.
- The rolling deployment is tested with events and outbox rows written the way the release before wrote them, not with its image.
- The comparison of the events with the ledger reads all events and all lines of the wallets.

## When to decide again

- When the number of parts has to change. That needs a way to start the new parts at the position of the old ones.
- When the release before no longer runs anywhere: the mark on the event and the sender of the outbox for new notices can go.
- When a second kind of fact is read from the events, [#218](https://github.com/chrysaor/jaypay-rs/issues/218) and [#359](https://github.com/chrysaor/jaypay-rs/issues/359).

## Links

- [#159](https://github.com/chrysaor/jaypay-rs/issues/159), [#291](https://github.com/chrysaor/jaypay-rs/issues/291)
- [outlast 0.5.0](https://github.com/chrysaor/outlast/pull/7)
- `backend/services/money-service/src/adapter/notices.rs`, `backend/services/money-service/src/lib.rs`, `backend/services/money-service/tests/recharge_notices.rs`, `backend/services/money-service/migrations/0026_outlast_projection.sql`
