# 0181. Every ledger row carries the id of the transaction that posted it

## Release

0.21.0

## Status

accepted

## Context

The comparison of the bank balance keeps a sum of the ledger up to a cut-off and adds the entries recorded since. An entry is recorded at `now()` of its transaction, which is its start, so a transaction that started before the cut-off and commits after the sum was read adds an entry the sum never counts. The comparison reads two days of the ledger again to cover this window, and an entry committed later than that is missed. The reviewed design of [#679](https://github.com/chrysaor/jaypay-rs/issues/679) replaces the window with a checkpoint of the transaction ids PostgreSQL has finished, and needs to know which transaction posted each row. This first step records that id and nothing reads it yet.

## Options

1. The writer of the ledger names `pg_current_xact_id()` in its inserts.
2. The columns get `pg_current_xact_id()` as their default, and the writer keeps its statements.
3. A trigger sets the column.

The owner accepted 2 with the review of the design. Option 1 needs the release before and this release to write different statements while both run, and the release before would write rows without an id. Option 3 puts logic in the database, which the repository does not do.

## Decision

- `ledger_entry.posting_xid` and `ledger_line.posting_xid`, type `xid8`, money migration `0056`, default to `pg_current_xact_id()`, so an insert of the release before gets the id of its own transaction.
- `CHECK (posting_xid IS NOT NULL) NOT VALID` on each table refuses a new row without the id. It is never validated: the rows recorded before the migration keep no id and are summed apart, by their time, as the design says.
- The migration takes `ledger_entry` and `ledger_line` with `LOCK TABLE` before it changes them, and waits at most 250 milliseconds for each lock with `SET LOCAL lock_timeout`. A statement that comes after it queues behind its lock, and waits at most `DATABASE_LOCK_WAIT_MS`, 1 second unless set, so the migration gives up first, after at most 500 milliseconds in all, and no request is refused for it while the wait is left at its default. money-service tries it again every second, up to 60 times, before the start fails. The reviewed design had 5 seconds. The local review of the code found that requests would fail behind such a wait.
- money-service applies its migrations on one connection it takes out of the pool, without the limits of locks and statements of the pool, under an advisory lock of its own taken before it looks at the index, so instances that start at once do not drop an index another is building. It takes the lock with `pg_try_advisory_lock` every 200 milliseconds and turns off the lock of sqlx, because a session that waits in `pg_advisory_lock` holds a snapshot, and `CREATE INDEX CONCURRENTLY` waits for that snapshot while the session waits for the lock its builder holds: the local review found the deadlock, and a test of three instances that start at once showed it.
- Migration `0057` builds `ledger_entry_posting_xid` with `CREATE INDEX CONCURRENTLY` outside a transaction. Before it runs, the service drops an index of that name that is not valid or not on `(posting_xid)` while `0057` is not recorded, and logs it. An index that is wrong after `0057` is recorded is left and logged as an error, for a person to look at.
- One transaction posts every entry and line it writes under one id, also across savepoints.

## What we gave up

- The rows of the ledger before `0056` stay without an id for good, and the constraint stays not valid. A check that every row has the id cannot be the constraint.
- `ledger_line` gets no index on the id yet. The reads that need it come with the checkpoint.
- The service drops and builds an index by its name and definition, kept as text in the code. Another index built concurrently by a later migration needs its own entry there.
- A reader that keeps the journal locked for more than a minute, such as a long report, stops the start of money-service until it ends.
- `CREATE INDEX CONCURRENTLY` waits without a limit for every transaction older than it. A transaction open for longer than the startup probe allows, 300 seconds in the chart, makes Kubernetes restart the pod before the index is built, and the next start drops the index left behind and builds it again. The migrations move into a job of the release, outside the probe, with the roles of the design of #679. A `DATABASE_LOCK_WAIT_MS` set below 500 milliseconds makes requests fail behind the migration again.

## When to decide again

- When the rows before `0056` are archived or summed into one opening entry, the constraint can be validated.
- When migrations run as a job of the release instead of at the start of the service, with the roles of the design.

## Links

- [#679](https://github.com/chrysaor/jaypay-rs/issues/679)
