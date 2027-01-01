# 0318. A restore of the bank database is tested with a real backup, and the cutover has a model

## Release

0.23.0

## Status

accepted

## Context

The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) ends with two rows that are never deleted, see [0315](0315-one-request-closes-the-old-payouts-at-the-ledger-first-and-only-under-the-stop.md). A backup of banking-service from before the closure has no such row. After a restore the ledger is closed and the bank is open, and the bank has also lost the payout accounts, the attempts of the batches and the records of the transfers of after the backup. No test and no page of the runbook said what happens then. The rules of the handover were checked by tests of each service and by no model of the three together.

The tests of a restore so far, [the incarnation of the control](../../../runbooks/payout-control-incarnation.md) and the walks of the ledger, change rows by hand to stand for one. That fits a control row. It does not fit a database whose loss is the point: which tables go back together is what decides the outcome.

## Options

1. Stand for the restore by deleting the rows a backup would not have.
2. Take a backup with `pg_dump` and bring it back with `pg_restore` inside the test container, and decide in the test whether the bank goes back with the database.
3. Rehearse a restore in the Compose stack only.

For the rules: tests alone, or a model in [the models of the settlement gate](../../../models/settlement-gate/README.md) beside them.

## Decision

Option 2, and a model.

- **A real backup.** `tests/support/backup.rs` of banking-service dumps the database and restores it with `--clean --single-transaction`. A test cannot forget a table, and a table that a later migration adds goes back without a change of the test.
- **The bank is outside or inside.** The stand-in of the bank keeps its records in tables of the same database. A real bank is not in the backup. So each test names one of two: the bank goes back with the database, as in this repository, or it keeps what it received, for which the helper copies the tables of the stand-in past the restore.
- **What the tests fix.** A restored bank that is open books an old payout again and refuses it again after a second closure. The first closure is not kept: the second one is a new row with a new time. A payout that moved after the backup is never proved `NOT_SENT` while the bank remembers it. The same old payout sent to an open restored bank reaches the bank again under its request id. A batch that moved is not sent again and is kept as a movement once an account is eligible. No account is designated while the bank is open, and a new designation waits its two banking days again.
- **The old sender asks for no grant.** 0315 says that with the ledger closed and the bank open the old sender gets no grant. No code of payment-service or of banking-service asks money-service for the grant of one payment in this release, so the closed single grant holds nothing of the old sender. Between the two closures, and after a restore of the bank, only the stop of every payout holds it. The request of 0315 does not lift the stop and the runbook forbids it, so the order of 0315 stands. The runbook now says which of the two holds.
- **The model.** `SenderHandover` has one payment, the two closures, the stop, the old transfer with its record and with the bank, the handover, the raise and the refusal, one batch and one restore of the bank. Eight weaker rules each break an invariant. It is in the gate with the other models.
- **Nothing is fixed here.** No path was found on which money leaves twice while the bank answers one request id once. Two gaps make a merchant wait and are left to the owner: a merchant whose first payout account was designated before the restore has no route to a new designation, and a payout that was handed over after a backup of the ledger is in no batch of the restored ledger.

Option 1 tests what the author of the test thought of. Option 3 costs a stack for each case and still runs the bank inside the database.

## What we gave up

- The tests restore the whole database at once, between two requests. A restore while a request is under way is not tested, and the model forbids it.
- A restore of money-service or of payment-service in the middle of a cutover has no test. The runbook says what to do and says that it was not tested.
- The model has one payment and one request id. Two attempts of one payment, the payout account with its two banking days and a second restore are not in it.
- A bank that answers one request id twice pays twice after a restore, in the model and in the test that shows the second delivery. Nothing in banking-service can prevent that once its own row is gone.

## When to decide again

When the old sender is removed, the tests of an old payout and the model go with it. Earlier, when a route gives a merchant a payout account again after a restore, or when the bank becomes a service of its own with its own database.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [After a restore of a database](../../../runbooks/payouts-by-batch.md#after-a-restore-of-a-database), [the model](../../../models/settlement-gate/README.md), [the limits](../../../limitations.md)
