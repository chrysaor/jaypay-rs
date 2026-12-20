# 0195. The grants of money-service live in its migrations and a test holds their list

## Release

0.21.0

## Status

accepted

## Context

Decision [0194](0194-money-service-signs-in-with-a-role-that-owns-nothing.md) gives money-service the role `money_service`, which owns nothing and holds only what was granted to it. The design of step E of [#679](https://github.com/chrysaor/jaypay-rs/issues/679), which the owner reviewed and decided on 2026-12-20, says where the grants are written, what shape each table gets and how a grant that is missing or one too many is found.

## Options

Where the grants are written:

1. `ALTER DEFAULT PRIVILEGES`, so that every table `money_owner` creates is granted to the service.
2. A migration grants what exists, and every later migration that creates a table grants it in the same file.

How the list is kept true:

1. The migration is the list.
2. A test signs in as the service, asks the server what it holds on every object of the schema, and compares the answer with a list of its own.

## Decision

- Option 2 for where. A table whose migration forgot its grant stays closed to the service, and the test fails in the same PR, rather than every new table being open to it by default.
- Option 2 for the list. `tests/privileges.rs` of money-service compares every table, column, sequence, function, the schema and the database with its list, and fails on a privilege missing and on one beyond it.
- Migration `0065` grants by the shape of each table: the journal `SELECT` and an `INSERT` of the columns the code names, so `posting_xid`, `line_id` and `currency` stay with the server; evidence `SELECT, INSERT`; state `SELECT, INSERT, UPDATE`, without `INSERT` where the code never inserts; `DELETE` only on the queues of `outlast` and the two tables of proofs still owed; `approval_request` column by column, so what a request asked for cannot be rewritten; `bank_balance_checkpoint` `UPDATE` of `row_lock_permit` only.
- No `TRUNCATE`, `REFERENCES`, `TRIGGER`, `MAINTAIN`, grant option, `CREATE` or `TEMPORARY`, and no grant on a sequence: identity columns need none.
- Every test of money-service runs the application as `money_service` on a database the real `create-databases.sh`, the bootstrap and the migrator made, so a statement that lacks its privilege fails its test.

## What we gave up

- Every migration that adds a table or a column the service writes carries its grant, and the list in the test changes with it.
- A statement no test drives is not proven to hold its privilege.
- Tests that arrange a state the service may not write, or that read what other sessions wait on, do it through a second connection of the administrator.

## When to decide again

- When the list grows hard to keep, a check that derives it from the statements of the code can replace the hand-written one.
