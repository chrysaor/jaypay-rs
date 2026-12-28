# A restored money database lost its grants

## What happened

An isolated PostgreSQL test copied the `money` database without its database grants. A non-superuser administrator ran the bootstrap after the copy, and it succeeded while `PUBLIC` still had the default database privileges.

## Cause

The bootstrap ran its access check only before it transferred ownership. The restored database already belonged to `money_owner`. The provisioning script skipped its grants because the administrator lacked the owner's privileges.

## Fix

Check database access on every bootstrap. Hold the bootstrap if `PUBLIC` can connect or create temporary tables, or if a required role cannot connect. Continue to repair access through the existing provisioning script. See the [recovery procedure](../runbooks/money-migrations.md#repair-database-access-after-a-restore).

## Why the checks missed it

Existing tests covered incomplete provisioning before the transfer and repeated bootstrap after the transfer with intact grants. Neither recreated the grants lost during a restore of an already owned database.

## What changed so it is caught next time

The restore test copies the database without its grants and exercises a non-superuser bootstrap. Additional cases check partial grants after ownership transfer. The tests check refusal on retry, recovery through provisioning and release of the temporary owner membership.
