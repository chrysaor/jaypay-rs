# 0194. money-service signs in with a role that owns nothing

## Release

0.21.0

## Status

accepted

## Context

money-service signs in to the database `money` as `jaypay`, which owns every object there and is the superuser of the server in Compose and in the clusters of this repository. A defect or a stolen credential of the service can then rewrite the journal, turn a trigger off or choose a `posting_xid`. The checkpoint of the bank balance rests on a journal that only grows and on transaction ids that only the server gives, [#679](https://github.com/chrysaor/jaypay-rs/issues/679), so step E of its design asks the database, not only the code, to refuse the rest. A review of the first draft of the design checked it against the code, and the owner decided the open questions on 2026-12-20.

## Options

1. Keep `jaypay` and rely on the code and the triggers that keep rows.
2. Three roles: `money_owner` owns everything and cannot sign in, `money_migrator` signs in and becomes `money_owner` to migrate, `money_service` signs in, owns nothing and holds only what a migration granted.

For the migration `0020`, which runs `CREATE ROLE`:

1. Give `money_owner` `CREATEROLE`.
2. Run the migrations up to `0020` once as the administrator, in a step of its own that also gives the objects to `money_owner`.

For the two tables of evidence the service locks rows of without changing them, `bank_balance_checkpoint` and `bank_balance_integrity_finding`, since PostgreSQL gives a row lock only to a role with `UPDATE` on a column:

1. Remove both row locks.
2. A column of `bank_balance_checkpoint` that only permits the lock, and remove the lock on the findings.
3. Option 2 and a trigger that refuses any update of the table.

## Decision

- Option 2 of the roles, for money-service only. The other services keep their logins and are tracked apart.
- Option 2 for `0020`. `CREATEROLE` is a right over the whole server, and a role that creates another administers it, so `money_owner` does not get it.
- Option 2 for the row locks. A repair holds the boundary of its head while it writes because a review of the repair found the race and a test proves the wait; that protection stays. `bank_balance_checkpoint` gets `row_lock_permit`, which a check keeps `NULL`, and the service gets `UPDATE` on that column and on no other column of the table. The lock on the findings of a step is taken only inside a transaction that already holds the advisory lock of the comparison, so it serialises nothing more and leaves the code.
- No trigger on the column. The owner judged that it would add little for one more trigger.
- The service is not given `pg_read_all_stats`, which would show it the statements of every database of the server, as for `wallet` ([#579](https://github.com/chrysaor/jaypay-rs/issues/579)).

## What we gave up

- The service can still write `NULL` again into `row_lock_permit`. That makes a new version of a row of evidence and changes no value a reader sees, and no check notices it.
- The administrator's password is used by one more step in every release, for the seconds the old migrations and the ownership take.
- `db_oldest_transaction_seconds` of money-service leaves out a transaction that another role, such as the migrator or a person, keeps open.
- `jaypay` stays the login of the other services and can still reach `money`.

## When to decide again

- When a baseline migration replaces the migrations up to `0020`, the step that runs them as the administrator can go.
- When the repair no longer needs to hold the boundary of its head, the column can go with the lock.
