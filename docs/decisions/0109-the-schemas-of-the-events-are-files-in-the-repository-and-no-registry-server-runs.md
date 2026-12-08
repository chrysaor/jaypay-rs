# 0109. The schemas of the events are files in the repository, and no registry server runs

## Release

0.16.0 (unreleased)

## Status

accepted

## Context

The topics, their producers, their readers and the shape of each record were described by hand, and nothing checked that the description and the code agree. [#416](https://github.com/chrysaor/jaypay-rs/issues/416) asks for an AsyncAPI document of every topic with the schema of each record as a file, for a gate that fails when a producer writes what its schema refuses or when the document and the code name different topics, for documentation generated from the document, and for a decision on a schema registry: start with the files and the check in the repository, and say what would make a registry server worth running.

## Decision

- `docs/events/asyncapi.json` is the AsyncAPI 3.0 document. `docs/events/schemas/` has one JSON Schema file for the envelope and one for each type and version.
- `scripts/verify/events.py` runs in the `docs` step. It compares the services that write and read each topic in the code with the document, the schema files with the ones the document names, and the events table of `docs/events.md` with what the document gives. `make events` writes that table.
- A Rust test validates what the type of each producer serializes against its schema, with the `jsonschema` crate as a test dependency only.
- No registry server runs. Every producer and every reader is built from this repository and released together, so the gate sees both sides of every topic before a merge.
- A registry server becomes worth running when one of these is true: a producer or a reader is built outside this repository, a service is released on its own schedule so that the gate no longer sees both sides at once, or the records move from JSON to a binary format whose reader needs the schema of the writer to decode a record.

## What we gave up

- Nothing refuses a record at the broker. A producer that was built past the gate can still write a record its schema refuses, and the reader parks it.
- The check finds a writer or a reader by the calls the code makes today, `Producer::new`, `Subscription::new`, `FlowEvents::start` and `flow::consume_steps`. A new way to reach Kafka needs a line in the script.
- The AsyncAPI document is not checked against the AsyncAPI specification by a tool, only read by the script.
- The test dependency brings 20 crates into `Cargo.lock`.
