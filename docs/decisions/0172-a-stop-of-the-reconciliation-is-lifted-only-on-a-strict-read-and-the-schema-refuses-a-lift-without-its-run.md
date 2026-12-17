# 0172. A stop of the reconciliation is lifted only on a strict read, and the schema refuses a lift without its run

## Release

0.21.0

## Status

accepted

## Context

Decision [0171](0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md) made money-service name the scope of what differs and answer a strict read. payment-service still lifted a stop of the reconciliation on the word of a settlement manager alone, with `UPDATE ... WHERE lifted_at IS NULL`, which lifts whichever stop is in force and reads no ledger. The review of the settlement gate of pull request 3 of [#686](https://github.com/chrysaor/jaypay-rs/issues/686) asked that a lift rests on a read made after the stop, that it lifts exactly the stop it read, and that a payout that read the ledger before a stop cannot start after it.

On 2026-12-17 the owner accepted the decisions this record builds. D6 makes this pull request B, the guarded lift and its rollout fence, which keeps the stop of every payout on any mismatch and makes an unsafe lift of the release before fail closed. D7 puts the fence into the schema as a check. D8 gives the read of a lift 15 seconds and says that an unsuccessful, missing, late, malformed or incompatible answer allows neither a payout nor a lift.

## Options

For a lift from an instance of 0.20.0 during a rollout:

- **A check of the schema.** A lift of a stop of the reconciliation without the run of its lift fails, whoever writes it.
- **A convention.** Every instance of 0.21.0 lifts with evidence, and the rollout is trusted to leave no instance of 0.20.0.

For the rows of stops of the reconciliation that were lifted before the migration:

- **`NOT VALID`.** The check holds for rows written from now on, and the old rows stay as they are.
- **A made-up run.** The migration fills `lift_run_id` of the old rows so that the check can be validated.

## Decision

A check of the schema, because D7 prefers it to a convention that depends on every replica behaving correctly. `NOT VALID`, because D7 says not to fabricate evidence ids and not to drop the guard.

- **One reading of the answer.** payment-service reads `GET /ledger/reconciliation` into one of four: clean, strict or not, a mismatch of merchants only, a global mismatch, or unread. An answer without `contract` is an answer of 0.20.0: its mismatch is global and its clean answer is never strict. An answer that is not 2xx, a 429, a timeout, a `contract` other than 2, and a field of contract 2 that is missing or contradicts another are unread. A settlement run and the three actions of staff that reach the bank or the ledger pay only on clean, stop every payout on either mismatch, and do nothing on unread. Nothing is narrowed until pull request C.
- **The lift.** A lift reads the stop in force of its scope. For a stop of the reconciliation it then asks for `?freshness=strict` with `x-jaypay-deadline-ms: 12000` and a client timeout of 13 seconds for this call alone, and goes on only with a strict clean answer of contract 2 whose run is newer than the run of the stop and than every mismatch noted on it. It lifts that stop by `stop_id`, cause and scope with `lifted_at IS NULL`, and keeps the run in `lift_run_id`. The proof is used within 15 seconds of the request for the read, checked under the lock below, so the answer, the lock and the write fit into the 15 seconds of D8 with 2 seconds left after the last moment an answer is taken. A stop that was lifted meanwhile answers 409 `PAYOUTS_NOT_STOPPED`, and a stop stored since is not lifted. A read that differs answers 409 `LEDGER_NOT_RECONCILED` with its `runId`, anything else 503 `LEDGER_NOT_READ`. A stop of 0.20.0 without `run_id` needs the same read. A stop by staff is lifted without a read.
- **The runs.** A stop of the reconciliation keeps `run_id`, the run that found it, null when the answer named none. A run or an action that finds the ledger off while such a stop is in force notes its run in `latest_run_id` under the exclusive lock, when it is newer, so a lift whose read started before that run is refused with 409 `LEDGER_NOT_RECONCILED` and that run. The order of runs is the order of their ids, which money-service gives when a run starts.
- **The fence of every payout.** `start_payout` and the rows of ask-again, new-attempt and settle-again take a shared advisory lock of the transaction and read whether a stop of every payout is in force, in the transaction that admits them. A stop of every payout and its lift take the same lock exclusively. The lock is taken just before the write it guards and waited for 8 seconds, below the 10 of a statement, where other locks wait 1 second, and a settlement run stores its stop in up to three tries and pays nothing out when none succeeds. A run that is not admitted leaves the payment for the next run, and an action answers 409 `PAYOUTS_STOPPED`.
- **The schema.** Payment migration `0044` adds `run_id`, `lift_run_id` and `latest_run_id` as nullable and their checks: each is above 0 when present, `latest_run_id` is above `run_id` and only on a stop of the reconciliation, `lift_run_id` is above both, a stop in force has no `lift_run_id`, and `payout_stop_ledger_lift_requires_evidence`, `cause <> 'LEDGER_DOES_NOT_RECONCILE' OR lifted_at IS NULL OR (lift_run_id IS NOT NULL AND lift_run_id > 0)`, `NOT VALID`. The trigger `payout_stop_is_kept` now also refuses a change of `run_id`, a `lift_run_id` set outside the one change that lifts the row, and a `latest_run_id` that does not grow.
- **The release before.** The lift of a stop of the reconciliation by 0.20.0 fails on the check, and the stop stays in force. D7 accepts that loss for the time of a mixed deployment and says never to relax the fence to get the old lift back. Its stop and its lift of a stop by staff work as before, and `tests/previous_release.rs` runs its statements against the new schema. The steps are in [the runbook](../runbooks/payout-stop.md#rollout-and-rollback).
- **What is counted.** `jaypay_ledger_gate_unread_total{reason}` counts the answers payment-service could not use.

## What we gave up

- During a rollout and after a rollback of payment-service, nobody lifts a stop of the reconciliation through an instance of 0.20.0.
- Against a money-service of 0.20.0 no stop of the reconciliation is lifted at all.
- The id of a run is given before its snapshot is taken, in another transaction. Two runs of two instances that start within that moment can read in the other order, and a lift can then pass a mismatch that a run with a smaller id read later.
- A mismatch found while a stop by staff is in force is not noted anywhere until pull request C keeps it as an obligation.
- A lift takes up to 15 seconds and is refused when money-service is busy, where it answered at once before. The route of the lift on the settlement site waits 20 seconds, where every other route waits the 15 of the gateway, so the gateway does not answer 504 for a lift that payment-service still writes.
- The check proves that a run is named. Whether that run exists, is fresh and is clean stays with payment-service, as D7 says.
- An instance of 0.20.0 takes no lock, so the fence holds only between instances of 0.21.0.
- The check is never validated while the old rows exist.

## When to decide again

- When pull request C stops the payouts of one merchant: the lift of a global stop that leaves merchants held, and the fence of a stop of one merchant.
- When a full validation of the check is wanted: D7 asks for an explicit, immutable mark of the old rows together with the rule.

## Links

- [#686](https://github.com/chrysaor/jaypay-rs/issues/686)
- Decision [0171](0171-a-reconciliation-of-the-ledger-names-the-scope-of-what-differs.md)
- Decision [0056](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/decisions/0056-payout-stop-on-an-unreconciled-ledger.md)
