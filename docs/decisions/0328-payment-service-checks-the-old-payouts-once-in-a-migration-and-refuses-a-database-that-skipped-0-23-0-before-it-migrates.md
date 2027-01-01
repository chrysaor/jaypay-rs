# 0328. payment-service checks the old payouts once in a migration, and refuses a database that skipped 0.23.0 before it migrates

## Release

0.24.0 (unreleased)

## Status

accepted

## Context

payment-service 0.23.0 read `payout`, `payout_payment`, `payout_stop`, `refund_line_authority` and `old_payout` at every start, and `old_payout_handover` in its check against the ledger, see [0322](archive/0.23.0/0322-a-database-with-old-payouts-that-are-not-ended-does-not-start-and-the-ended-ones-are-kept-in-a-table-of-their-own.md). 0.25.0 drops all of them but `old_payout`, see [0327](0327-the-old-tables-go-in-two-releases-and-each-drop-refuses-a-database-with-open-work.md), so 0.24.0 may not read them while it runs, or 0.24.0 would not start on the schema 0.25.0 leaves.

The start of 0.23.0 migrated in two steps. It brought the schema to that of 0.22.0, read what 0.21.0 and the old sender left, and only then ran its own migrations. That order is what kept a database of 0.22.0 with open old work unchanged. A check that is only a migration of 0.24.0 comes after migrations `0056` to `0084`, which copy and change rows, so it is too late for a database that skipped 0.23.0.

The check of the payments against the ledger named a payment as tried by the old sender when `old_payout` held an attempt and `old_payout_handover` held no taken handover. The commit that handed a payment over wrote `payout_preparation.batch_source = 'HANDOVER'` in the transaction that took the handover, and refused a payment that already had a row of `payout_preparation`. Nothing in the schema ties the two.

## Options

For a database that skipped 0.23.0:

- A migration numbered below `0056`. sqlx would apply it first, but a new migration has to take a higher number than the last release, and the check of the migrations refuses it. Weakening that check for one file was not considered further.
- A change of migration `0056`. A released migration does not change, and its checksum is kept in every database.
- The two steps of 0.23.0, kept. Every start would go on reading the tables that 0.25.0 drops.
- A look at the table of the migrations before any migration runs, in the code of the start.

For the old work on a database of 0.23.0:

- The check of each start, kept. Same objection as above.
- One migration that reads once and raises.

For the handover:

- Read `old_payout_handover` until 0.25.0 and change the read there. 0.25.0 would have to change a read and drop the table it reads in one release.
- Read the mark of `payout_preparation`, and let the migration refuse a database where a payment with an old attempt has the handover without the mark or the mark without the handover.

## Decision

The start of payment-service takes the lock of the migrations, reads which migrations the database holds and refuses one that holds any migration and not `0084`, the last of 0.23.0, with `NOT_UPGRADED_THROUGH_0_23_0`. It reads nothing else and changes nothing. `Database::migrate_since` of `jaypay-common` does this on the connection that migrates, under the advisory lock sqlx takes for a migration, so an instance that starts while another one makes a new database waits and then finds `0084`. It waits for that lock without a limit of time, as the migrations do, because the pool of a service ends a statement that waits longer for a lock than the pool allows. A database without a migration, and one with an empty table of the migrations, is new and is migrated.

Migration `0085` reads the old work once and raises, and changes nothing either way:

- `REFUND_LINE_NOT_TURNED`, `HANDOVER_NOT_ENDED` and `NOT_HANDED_OVER`, as the start of 0.23.0 read them.
- `OLD_PAYOUTS_NOT_ENDED` with the number of each kind: the six kinds of a payout that is not ended, `OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT`, `OLD_PAYOUT_HANDOVER_NOT_ENDED`, and the new `OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK`.

After it, no statement of the service reads `payout`, `payout_payment`, `payout_stop`, `refund_line_authority` or `old_payout_handover`. The start still reads `payout_authority` and `old_payout` and refuses `NOT_HANDED_OVER` and `HANDOVER_NOT_ENDED`, which needs no table that goes.

The check against the ledger reads `payout_preparation.batch_source = 'HANDOVER'`. On every database that passed migration `0085` it answers row for row what the read of 0.23.0 answers.

`PAYMENT_PAID_OUT_NOT_SETTLED` and `PAYMENT_NOT_PAID_OUT` are not in the migration. 0.23.0 read them only at the start that kept the old payouts, and a paid payment that 0.22.0 quoted later is listed as `PAYOUT_QUOTED_OUTSIDE_THE_BATCHES`.

## What we gave up

A database that 0.24.0 began to make and that stopped between its first migration and `0084` is refused like one of an older release, because the table of the migrations cannot tell them apart. Nothing served on such a database, so it is made again.

An instance of 0.22.0 that writes a payout after migration `0085` ran is seen by no start. 0.23.0 refused the next start. The stop of every payout and the end of the last instance of 0.22.0 before 0.23.0 hold this, and 0.24.0 is deployed on 0.23.0 only.

No request ends `OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK`. No release wrote such a row.

The message of a refusal by the migration comes from PostgreSQL through sqlx, so it names the migration before the code.

## When to decide again

When a database is refused with `OLD_PAYOUT_HANDOVER_WITHOUT_ITS_MARK`, or when another service has to refuse a database by the release it came from.

## Links

- [#963](https://github.com/chrysaor/jaypay-rs/issues/963)
- `tests/upgrade_from_0_23_0.rs` and `tests/reads_without_the_handover_table_until_0_25_0.rs` of payment-service, `tests/database_migrations.rs` of `jaypay-common`
- [The old payouts before 0.23.0](../runbooks/old-payouts-before-0-23-0.md#the-upgrade-to-0240)
