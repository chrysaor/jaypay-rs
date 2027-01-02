# A payout control after a recovery

`payout_control.incarnation` of money-service names one life of the control row. The reconciliations and the commands that the control trusts carry it, and so does the activation that payment-service keeps from [the handover](payout-authority-cutover.md). When the database of money-service is restored from a backup or moved to a copy that may have lost its last transactions, the control row and its blocks are those of the past, and a stop that was written after the backup is gone. The incarnation is then replaced by hand, so that nothing that was read or decided in the old life permits a payout in the new one. Decision [0174](../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) says why it is done by hand.

This page is also where `PayoutAuthorityWithoutEnforcement` leads, and 409 `ACTIVATED_FOR_ANOTHER_HANDOVER` of a handover with 0.21.0.

A database that nobody used needs none of this at its start: money-service enforces its control from the migration, and payment-service adopts the first incarnation by itself, once, see decision [0210](../decisions/archive/0.22.0/0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md). Its `activation` has `runId` 0 and a key that starts with `payment-first-control-`, and `payout_authority_change` holds one `INCARNATION_ADOPTED` by `payment-service` with `from` null. A second incarnation is never adopted by itself, so the steps below are the same for it.

Three people do it: the owner of money-service changes its database, a settlement manager stops and lifts, and a staff member with the role `settlement-admin` sends the adoption. An admin of the realm gives that role for the incident and takes it back afterwards. The payouts start again at step 6 and at no step before it.

The order is: replace the incarnation, stop every payout, let a reconciliation complete, put the stops of the merchants back, adopt, lift the stop of every payout, confirm.

## What holds the payouts meanwhile

- money-service refuses every new payout entry from the moment the incarnation is replaced until a reconciliation of the new incarnation completes: evidence of another incarnation opens nothing.
- payment-service starts nothing while the control it reads is not of the incarnation of its activation. Its runs end as `CONTROL_UNREAD`, the Payout stop page says that the control was not read, and `SettlementPayoutsStopped` fires.
- From step 2 on the stop of every payout holds them, also after the adoption, until a settlement manager lifts it in step 6.

## 1. Replace the incarnation in money-service

Before money-service takes traffic again when that is possible, and otherwise as the first thing after the restore, in the database of money-service:

```sql
UPDATE payout_control
SET incarnation = gen_random_uuid(), revision = revision + 1, changed_at = now()
RETURNING incarnation, revision, enforced_since;
```

Keep the answer with the incident, and give the new incarnation to the person who sends step 5. `enforced_since` must not be null in an environment that was handed over. When it is null, the backup is from before the handover: stop here, the handover itself has to be looked at with what payment-service keeps in `payout_authority`, and no payout starts meanwhile. Step 5 answers 409 `PAYOUT_CONTROL_NOT_ENFORCED` for such a control.

## 2. Stop every payout

A settlement manager stops every payout on the Payout stop page, with the reference of the incident. The page offers the stop although it does not read the control, and the stop is written in money-service before anything is adopted, see [the control is not read](payout-stop.md#the-control-is-not-read).

- The page does not list a stop while it does not read the control. Read it in `blocks` of `GET /ledger/payout-control`: one block with the scope `GLOBAL` and the cause `STAFF`. The same stop sent again answers 409 `PAYOUTS_ALREADY_STOPPED`.
- Nothing is lifted before the adoption: a lift answers 503 `PAYOUT_CONTROL_NOT_READ` until step 5. A stop that was written by mistake is lifted after it.
- A block of every payout that the ledger or a reconciliation opened is not this stop. Step 5 asks for the one a staff member wrote.

## 3. Let a reconciliation of the new incarnation complete

Follow [the reconciliation of the ledger](ledger-reconciliation.md) until `GET /ledger/reconciliation/runs` shows a completed run that began after step 1, scheduled or asked for. The schedule brings one within 30 minutes. [Ask for one](ledger-reconciliation.md#ask-for-a-run) with `freshness=strict` instead of waiting. It closes an evidence gap that 0.23.0 left in the old life, and it opens the block of the ledger when the restored ledger does not reconcile, which is then handled as [the payout stop](payout-stop.md) says. Until a run of the new incarnation completed, step 5 answers 409 `NO_RECONCILIATION_OF_THE_INCARNATION`.

## 4. Put back the stops of the merchants that the backup lost

Read the open blocks in `GET /ledger/payout-control`. Compare them with what was open before the incident: the last answer of the Payout stop page that was kept, the change tickets, and the rows of `payout_block_read` in payment-service, which hold the blocks of one merchant at its last read:

```sql
SELECT merchant_number, block_id, cause, opened_at FROM payout_block_read ORDER BY merchant_number;
```

- Compare by `merchant_number` and not by `block_id`: a stop that is written again gets another `block_id`, and step 5 compares the merchants.
- The table holds the blocks of one merchant only. A stop of every payout is not in it, so nothing here tells whether one was open before the incident. The stop of step 2 stands in its place, and the person who lifts it in step 6 decides with the change tickets whether it stays.
- A merchant whose block has the cause `PAYMENT_CHECK` is written again as a stop of staff too, because step 5 asks for a block of each. The first run after the adoption opens the block of the check again while its finding is open, so lift the stop of staff then.
- The table is as old as the last read of the control before the incident, up to one settlement run. A stop that was lifted after that read is still in it. Write it again all the same, and lift it after step 5 with the reason.
- The first read of the control after the adoption writes the table again with the blocks of the new incarnation. The record of the adoption keeps the rows of before in `blocksReadBefore`, see step 5.

A settlement manager writes each missing stop again on the Payout stop page, with the reference of the incident. As in step 2, read them in `GET /ledger/payout-control`.

## 5. Adopt the incarnation in payment-service

A staff member with the role `settlement-admin` sends [`POST /settlement/payout-authority/adoption`](../api-contract.md#post-settlementpayout-authorityadoption) through the gateway of the settlement site, with `from`, the old incarnation from `activation.incarnation` of `GET /settlement/payout-authority`, `to`, the new one from step 1, a reason code, a reason and the reference of the incident.

`outcome` `ADOPTED` says that payment-service follows the new incarnation. No payout starts: the stop of step 2 is open, and the request adopts nothing without it. The answer lists the open blocks it read in `blocks`.

A refusal changed nothing. What to do for each one:

| Answer | Do |
| --- | --- |
| 503 `PAYOUT_CONTROL_NOT_READ` | money-service did not answer. Send the same request again |
| 404 | An instance of 0.21.0 answered, which does not know the request. Send the same request again until an instance of this release answers, or wait for the rollout to end |
| 409 `NOT_THE_INCARNATION_KEPT` | `from` is wrong. `incarnation` in the answer is the one payment-service keeps. Read `GET /settlement/payout-authority` again |
| 409 `NOT_THE_INCARNATION_OF_THE_CONTROL` | `to` is not what money-service answers now. `incarnation` in the answer is. Ask the owner of money-service whether step 1 ran again, and do not adopt a value nobody handed over |
| 409 `PAYOUT_CONTROL_NOT_ENFORCED` | The backup is from before the handover. Stop, as step 1 says |
| 409 `NO_RECONCILIATION_OF_THE_INCARNATION` | Step 3 has not ended |
| 409 `PAYOUTS_NOT_STOPPED_FOR_THE_ADOPTION` | Step 2 is missing, or its stop was lifted in money-service. Stop every payout |
| 409 `STOPS_NOT_PUT_BACK` | `merchantIds` names each merchant of `payout_block_read` without an open block. Step 4 for each, then send the request again |
| 409 `NOTHING_ADOPTED_YET` | This database adopted no control. See [below](#a-database-of-payment-service-that-adopted-nothing) |

The same request sent again, after a lost answer or to another instance, answers `outcome` `ADOPTED_BEFORE` with `adoptedBy` and `adoptedAt` of the first one, and writes nothing.

The record is one row of `payout_authority_change` with the change `INCARNATION_ADOPTED`, the staff member in `staff`, and in `detail` `from`, `to`, the reason, the reference, the `revision` and `evidenceReadAt` of the control, the open `blocks` it answered and `blocksReadBefore`:

```sql
SELECT changed_at, staff, detail FROM payout_authority_change
WHERE change = 'INCARNATION_ADOPTED' ORDER BY change_id DESC LIMIT 1;
```

## 6. Lift the stop of every payout

The Payout stop page reads the control again and lists the stop of step 2 and each stop of step 4. A settlement manager compares the list with what step 4 noted, and then lifts the stop of every payout with the reference of the incident, unless a stop of every payout was open before the incident and is meant to stay. The next settlement run pays out what no block holds. This lift is what starts the payouts again.

## 7. Confirm

- The Payout stop page reads the control and lists the blocks that are meant to be open.
- `jaypay_payout_control_enforced` is 1, `jaypay_settlement_payout_authority{state="MONEY"}` is 1, and `PayoutAuthorityWithoutEnforcement` and `SettlementPayoutsStopped` end.
- The next settlement run pays out what no block holds.
- The row of `payout_authority_change` of step 5 is attached to the incident.

## A database of payment-service that adopted nothing

payment-service logs at `ERROR` that it never decided a payout and that the control it read is not adopted, and starts nothing, see [the states of the authority](../flow-states.md#settlement-and-payout).

- `NOT_ENFORCED`: money-service was used before the handover and its control was never enforced. It records no payout until then, decision [0217](../decisions/archive/0.22.0/0217-money-service-records-no-payout-while-its-payout-control-is-not-enforced.md). Hand the stops over with both services at 0.21.0 by [the handover](payout-authority-cutover.md). It starts from this state, with no stop to import. This release does not start again on a handover that was paused and not ended.
- `ENFORCED_BY_A_HANDOVER`: money-service was handed over by another database of payment-service, so this one was made new or restored from before its first payout. Restore the database of payment-service that was handed over. Nothing adopts the control into an empty database, by a request or by itself.
- No reason and a `WARN` that money-service did not answer: check that money-service answers `GET /ledger/payout-control`. The next read adopts it.

Do not deploy payment-service 0.21.x on a new database before `jaypay_settlement_payout_authority{state="MONEY"}` is 1: it pays by the path of before the handover, and after its first payout nothing adopts the control and this release does not start on that database.

## What is not covered

- A caller of [`GET /ledger/payment-entries`](../api-contract.md#get-ledgerpayment-entries) gives up its place when the incarnation changes. After a dump was loaded into another server the walk stays refused, see [the walk of the new entries](money-migrations.md#the-walk-of-the-new-entries).
- The request compares the stops of the merchants with `payout_block_read` and nothing else. A stop that was opened and lost between the last read of the control and the incident is found only by the change tickets of step 4, and so is a stop of every payout.
- The request does not look at the age of the reconciliation. When it is older than the control allows, the adoption is taken, and the next run that pays the merchants asks for a reading before it moves money.
- A block that is lifted by a request to money-service itself, between the read of the request and its commit, is not noticed. No step here sends such a request.
- One person sends the adoption. Nothing asks a second person to approve it: the new incarnation comes from the owner of money-service, the request compares it with the control that answers, and the payouts wait for the lift of step 6.
- Nothing was rehearsed on a restored database, [#240](https://github.com/chrysaor/jaypay-rs/issues/240).
