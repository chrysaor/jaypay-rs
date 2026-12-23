# A payout control after a recovery

`payout_control.incarnation` of money-service names one life of the control row. The reconciliations and the commands that the control trusts carry it, and so does the activation that payment-service keeps from [the handover](payout-authority-cutover.md). When the database of money-service is restored from a backup or moved to a copy that may have lost its last transactions, the control row and its blocks are those of the past, and a stop that was written after the backup is gone. The incarnation is then replaced by hand, so that nothing that was read or decided in the old life permits a payout in the new one. Decision [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) says why it is done by hand.

This page is also where `PayoutAuthorityWithoutEnforcement` leads, and 409 `ACTIVATED_FOR_ANOTHER_HANDOVER` of a handover with 0.21.0.

A database that nobody used needs none of this at its start: money-service enforces its control from the migration, and payment-service adopts the first incarnation by itself, once, see decision [0210](../decisions/0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md). Its `activation` has `runId` 0 and a key that starts with `payment-first-control-`, and `payout_authority_change` holds one `INCARNATION_ADOPTED` by `payment-service` with `from` null. A second incarnation is never adopted by itself, so the steps below are the same for it.

Two people do it: the owner of money-service changes its database, and a settlement manager confirms the stops. No step here starts a payout before the last one.

## What holds the payouts meanwhile

- money-service refuses every new payout entry from the moment the incarnation is replaced until a reconciliation of the new incarnation completes: evidence of another incarnation opens nothing.
- payment-service starts nothing while the control it reads is not of the incarnation of its activation. Its runs end as `CONTROL_UNREAD`, the Payout stop page says that the control was not read, and `SettlementPayoutsStopped` fires.

## 1. Replace the incarnation in money-service

Before money-service takes traffic again when that is possible, and otherwise as the first thing after the restore, in the database of money-service:

```sql
UPDATE payout_control
SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()
RETURNING incarnation, revision, enforced_since;
```

Keep the answer with the incident. `enforced_since` must not be null in an environment that was handed over. When it is null, the backup is from before the handover: stop here, the handover itself has to be looked at with what payment-service keeps in `payout_authority`, and no payout starts meanwhile.

## 2. Let a reconciliation of the new incarnation complete

Follow [the reconciliation of the ledger](ledger-reconciliation.md) until `GET /ledger/reconciliation/runs` shows a completed scheduled run that began after step 1. It closes an evidence gap of the old life, and it opens the block of the ledger when the restored ledger does not reconcile, which is then handled as [the payout stop](payout-stop.md) says.

## 3. Put back the stops that the backup lost

Read the open blocks in `GET /ledger/payout-control`. Compare them with what was open before the incident: the last answer of the Payout stop page that was kept, the change tickets, and the rows of `payout_block_read` in payment-service, which hold the blocks of one merchant at its last read:

```sql
SELECT block_id, merchant_number, cause, opened_at FROM payout_block_read ORDER BY block_id;
```

A stop that is missing is written again in step 5, before any run. Note each one now.

## 4. Adopt the incarnation in payment-service

In the database of payment-service, with the old incarnation from `activation.incarnation` of `GET /settlement/payout-authority`, the new one from step 1, the name of the person and the reference of the incident:

```sql
WITH adopted AS (
    UPDATE payout_authority
    SET activation = jsonb_set(activation, '{incarnation}', to_jsonb(:'new'::text))
    WHERE state = 'MONEY' AND activation ->> 'incarnation' = :'old'
    RETURNING cutover_id)
INSERT INTO payout_authority_change (cutover_id, change, staff, detail)
SELECT cutover_id, 'INCARNATION_ADOPTED', :'staff',
       jsonb_build_object('from', :'old'::text, 'to', :'new'::text, 'reference', :'reference'::text)
FROM adopted;
```

It must answer `INSERT 0 1`. `INSERT 0 0` says that the authority is not `MONEY` or that the old incarnation is not the one kept, and nothing changed: read the row again. The row of `payout_authority_change` is the record of who adopted which incarnation and why.

From this statement on payment-service reads the control again, and its next run starts the payouts that no block holds. To keep them from starting before step 5, a settlement manager has the Payout stop page open and stops every payout as soon as the page reads the control, or the instances of payment-service are scaled to none for this step and step 5 is done by `POST /ledger/payout-blocks` on money-service.

## 5. Stop again what was stopped

A settlement manager writes each stop that step 3 noted, with the reference of the incident, on the Payout stop page, and lifts the stop of every payout of step 4 when one was written.

## 6. Confirm

- The Payout stop page reads the control and lists the blocks that are meant to be open.
- `jaypay_payout_control_enforced` is 1, `jaypay_settlement_payout_authority{state="MONEY"}` is 1, and `PayoutAuthorityWithoutEnforcement`, `SettlementPayoutsStopped` and `PayoutEvidenceGettingOld` end.
- The next settlement run pays out what no block holds.

## A database of payment-service that adopted nothing

payment-service logs at `ERROR` that it never decided a payout and that the control it read is not adopted, and starts nothing, see [the states of the authority](../flow-states.md#settlement-and-payout).

- `NOT_ENFORCED`: money-service was used before the handover and its control was never enforced. It records no payout until then, decision [0217](../decisions/0217-money-service-records-no-payout-while-its-payout-control-is-not-enforced.md). Hand the stops over with both services at 0.21.0 by [the handover](payout-authority-cutover.md). It starts from this state, with no stop to import. This release does not start again on a handover that was paused and not ended.
- `ENFORCED_BY_A_HANDOVER`: money-service was handed over by another database of payment-service, so this one was made new or restored from before its first payout. Restore the database of payment-service that was handed over. Nothing adopts the control into an empty database, by a request or by itself.
- No reason and a `WARN` that money-service did not answer: check that money-service answers `GET /ledger/payout-control`. The next read adopts it.

Do not deploy payment-service 0.21.x on a new database before `jaypay_settlement_payout_authority{state="MONEY"}` is 1: it pays by the path of before the handover, and after its first payout nothing adopts the control and this release does not start on that database.

## What is not covered

- A caller of [`GET /ledger/payment-entries`](../api-contract.md#get-ledgerpayment-entries) gives up its place when the incarnation changes. After a dump was loaded into another server the walk stays refused, see [the walk of the new entries](money-migrations.md#the-walk-of-the-new-entries).
- No request adopts an incarnation, so step 4 is a statement in the database, kept by its row of `payout_authority_change`.
- A block that was opened after the backup is found only by step 3. Nothing compares the blocks of before and after a restore by itself.
