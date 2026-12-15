# 0110. The services use the crate under its new name outlast, and the previous release reads its tables through views

## Release

0.17.0

## Status

accepted

## Context

The crate that gives the services their outbox, inbox, deadlines, sagas and event store was published as `durably` 0.1.0, see [decision 0086](archive/0051-0100/0086-durably-is-one-crate-in-its-own-repository.md). The owner renamed it to `outlast`, and its tables are named `outlast_*` from 0.2.0 on. [#395](https://github.com/chrysaor/jaypay-rs/issues/395) moves the services to it. A schema change only goes forward and the previous release must run on the schema a release leaves, see `CONTRIBUTING.md` and [decision 0041 of the Java version](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/archive/0001-0050/0041-schema-changes-only-go-forward.md), and 0.16.0 reads and writes `durably_outbox`, `durably_inbox`, `durably_deadline`, `durably_saga` and `durably_event`.

## Decision

- The workspace depends on `outlast` 0.2.1. 0.2.0 is not used: it also renamed the name under which a saga stores its deadlines and its inbox records, so it did not know the rows of 0.1.0. 0.2.1 keeps `durably-saga:<kind>`, so no row changes.
- One migration in money-service, money-query-service and payment-service renames the tables, their indexes and their named constraints to `outlast_*` and creates a view with the old name over each table. Each view selects every column of one table, so PostgreSQL lets 0.16.0 read it, insert into it, update it and delete from it.
- A test in each of the three services runs the migrations and then reads and writes through the old names.
- A later release drops the views, once 0.16.0 is no longer the release to go back to.
- The check of released migrations no longer compares the files that left `backend/libs` with the crate. It reads the last release only, and no release since 0.15.0 holds those files.

## What we gave up

- The old name stays in the database: in the views until a later release, in the names of the released migration files, and in `durably-saga:<kind>` for as long as the crate keeps it.
- `TRUNCATE` does not work on a view. No service uses it on these tables, and a test of 0.16.0 that does would fail on this schema.
- A primary key that PostgreSQL named after the old table keeps its name.
- Nothing compares the tables of the services with the SQL of the crate beyond the tests that compare the released migration files with the crate's text under the old names.
