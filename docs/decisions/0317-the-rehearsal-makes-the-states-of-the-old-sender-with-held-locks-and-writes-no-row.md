# 0317. The rehearsal makes the states of the old sender with held locks and writes no row

## Release

0.23.0 (unreleased)

## Status

accepted

## Context

The rehearsal of [0316](0316-the-rehearsal-moves-the-clock-of-the-databases-and-approves-its-limits-as-two-logins.md) closed the old sender in a stack that had paid nothing through it. The cutover of [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073) is judged by what happens to the payouts the old sender left halfway: quoted and not recorded, recorded and not sent, sent and refused, sent and never answered, moved at the bank without payment-service knowing. The handover decides each of them from the rows the old sender wrote, so a rehearsal has to get those rows from the old sender.

The old sender runs every 30 seconds in two instances, has no request that runs it now and stops at no step by itself. Three of the states exist only when it fails between two steps.

## Options

1. Write the rows of each state into `payment`, `payout` and `payout_payment`.
2. Stop a service at the right moment: kill money-service or payment-service between two steps.
3. Hold a lock on the one table the next step writes, pay, wait until the old sender left the state, and stop the payouts of that merchant before the lock is released.
4. A switch or a fault point in the released code.

## Decision

Option 3, and the rehearsal writes no row of a table of a service.

- **A lock makes the old sender stop where a fault would.** `LOCK TABLE payout_payment IN SHARE MODE` in the database of payment-service lets it quote a payout and have the ledger record it, and its attempt cannot be stored. `LOCK TABLE payout_obligation IN SHARE MODE` in the database of money-service lets it quote a payout the ledger cannot record. The services give up on a lock after a second, as they would on a database that is slow.
- **A stop of one merchant keeps the state.** It is set through the settlement site while the lock is held, and the lock is held three seconds longer so that no run that began before the stop is still waiting for it. The stops are lifted under the stop of every payout, as an operator would do.
- **The order follows from the lock.** Payouts that need an attempt, to the accounts the pretend bank refuses or never answers for, are made before the lock on `payout_payment`. A run of the old sender ends at the first attempt it cannot store, so no other payment may wait for an attempt while that lock is held.
- **Two requests are sent as payment-service**, with its proof of identity from the volume of the run, read by a container of the project: the transfer the bank moved without payment-service knowing, and the void of a transfer the bank keeps processing. No person and no gateway can send either. The transfer is sent under the stop of every payout and before the closure, so the old sender cannot send the same request id itself.
- **One attempt stays unproved on purpose.** The runbook starts no cutover while the preview shows `ATTEMPT_NOT_PROVED`. The rehearsal closes with one such payment, to show that the handover refuses it, that no batch takes it and that the preview shows it to the end. Its twin at the same merchant is voided and handed over.
- **The merchants of the rehearsal are the seed.** They are admitted before the closure, so none has a first payout account. One has a bank that is not listed: the designation refuses it and it names its own account. The traffic generator does not run in the rehearsal, so the merchant 0316 gave up, which waits as `ACCOUNT_NOT_REGISTERED` for the whole run, does not exist any more. A payment that nothing in the run made would be a payout of the old sender that the rehearsal cannot place among its states.
- **The checks are waited for with the clock.** The check of the payments against the ledger compares a payment six minutes after an earlier pass saw it. The rehearsal asks for a pass and moves the clock by seven minutes until a lap that began after the last handover has ended.
- **The steps are in one file.** `scripts/stack/rehearsal/cutover.py` adds them between the steps of the batches by name, and fails when a step it stands at is gone.

Option 1 tests the handover against rows the rehearsal believes the old sender writes. Option 2 depends on a moment inside 30 seconds and on which of two instances runs, and a killed instance changes more than one step. Option 4 puts a way to fail into the released code.

## What we gave up

- A payout whose money moved twice. No request makes one. `MOVED_MORE_THAN_ONCE` stays a case of the tests of payment-service.
- A crash of payment-service between the rows of a handover, and the binary of 0.22.0 beside this release. The tests of the services and [the runbook](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md) hold them.
- A lock is not the fault itself. The old sender sees a statement that fails after a second, not a connection that is gone.
- About three minutes of a run for the first check, because three passes are needed.

## When to decide again

When the old sender is deleted: `cutover.py`, its tests and its part of [the rehearsal](../testing.md#the-rehearsal-of-the-payouts-by-batch-in-compose) go with it, and this record stays as history.

## Links

- [#1073](https://github.com/chrysaor/jaypay-rs/issues/1073)
- [The rehearsal](../testing.md#the-rehearsal-of-the-payouts-by-batch-in-compose), [the cutover](https://github.com/chrysaor/jaypay-rs/blob/dc5714fa9262d6055d16a29fc2fceb93e1cbfd02/docs/runbooks/payout-sender-cutover.md)
- [0316](0316-the-rehearsal-moves-the-clock-of-the-databases-and-approves-its-limits-as-two-logins.md), [0315](0315-one-request-closes-the-old-payouts-at-the-ledger-first-and-only-under-the-stop.md)
