# 0108. Every event has one envelope with a version, and readers learn it a release before producers write it

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

Each Kafka topic carried the fields its first producer chose. No record said which version of its shape it was, and nothing said what a producer may change without breaking a reader. [#413](https://github.com/chrysaor/jaypay-rs/issues/413) asks for one envelope for every event, with an id, the type, the version of the shape, the time, the flow id, the id of what it is about and the payload, for rules for a change, and for a move to the envelope without a moment at which a reader cannot read a record already in a topic.

The repository has that rule for a schema already: a change is split over releases, and the previous release must run on what a release leaves.

## Decision

- The envelope has the seven fields the issue names: `id`, `type`, `version`, `occurredAt`, `flowId`, `subject`, `payload`. `backend/libs/common/src/event.rs` writes and reads it.
- A reader takes a record with `type`, `version` and `payload` as an envelope and any other record as its own payload, so the records already in a topic stay readable.
- A reader ignores a field it does not know. A version after the newest it knows, another type and an envelope that lacks a field are refused for good, which parks the record, decision [0106](0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md).
- The move takes two releases, as a schema change does. Release 0.16.0 teaches the readers. The producers write the envelope in the release after it. The same two steps bring in every later version.
- `docs/events.md` has the events and the rules. A test for each topic hands what the type of the producer serializes to the function of the reader.

## What we gave up

- The producers do not write the envelope in this release, so the fields of the envelope are not in a topic yet.
- A record of today that happened to carry the three fields `type`, `version` and `payload` would be read as an envelope. No producer writes those.
- The flow id and the time are in the envelope and, for a step, in the payload too.
- No schema registry checks a record at the broker. The schema files are [#416](https://github.com/chrysaor/jaypay-rs/issues/416).
